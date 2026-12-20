use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::common::*;
use detached_core::processes::{self, Definition};
use detached_forge_fake::{Pipeline, Status};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ElementId, InputEvent, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point, px,
    size,
};
use serde_json::json;

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id)?.label().map(String::from)
}

fn scroll_down(cx: &mut VisualTestContext, id: impl Into<ElementId>, dy: f32) {
    let center = cx.find(id).unwrap().bounds().center();
    cx.update(|w, cx| {
        w.dispatch_event(
            ScrollEvent {
                position: center,
                delta: ScrollDelta::Pixels(point(px(0.), px(-dy))),
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        w.render_frame(cx);
    });
    settle(cx);
}

fn show(cx: &mut VisualTestContext, name: &str) {
    cx.workspace(|w, cx| {
        let repo = w
            .repos()
            .iter()
            .find(|r| r.name == name)
            .unwrap()
            .path
            .clone();
        w.set_current(Some(repo), cx)
    });
    settle(cx);
}

fn click_in(cx: &mut VisualTestContext, scope: impl Into<ElementId>, id: impl Into<ElementId>) {
    let (scope, id) = (scope.into(), id.into());
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.within(scope).click(id, cx)
    });
    settle(cx);
}

fn project(sb: &Sandbox, cwd: &Path) -> PathBuf {
    let cwd = fs::canonicalize(cwd).unwrap().display().to_string();
    let cwd = cwd.trim_start_matches(r"\\?\");
    let name: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    sb.path("claude/projects").join(name)
}

fn past(sb: &Sandbox, cwd: &Path, id: &str, title: &str, age: u64) -> PathBuf {
    detached_core::chat_index::created(&sb.state, id, "claude").unwrap();
    let dir = project(sb, cwd);
    fs::create_dir_all(&dir).unwrap();
    let lines = [
        json!({"type": "user", "uuid": format!("{id}-1"), "parentUuid": null, "sessionId": id,
            "message": {"role": "user", "content": "fix it"}}),
        json!({"type": "assistant", "uuid": format!("{id}-2"), "parentUuid": format!("{id}-1"),
            "sessionId": id, "message": {"role": "assistant",
                "content": [{"type": "text", "text": "fixed"}]}}),
        json!({"type": "custom-title", "customTitle": title, "sessionId": id}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let file = dir.join(format!("{id}.jsonl"));
    fs::write(&file, text).unwrap();
    let at = SystemTime::now() - Duration::from_secs(age);
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(at)
        .unwrap();
    file
}

#[gpui_kit::test]
fn events_list_virtualizes_off_screen_rows(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    cx.simulate_resize(size(px(1000.), px(420.)));
    cx.activity(|s, cx| {
        for i in 0..80 {
            s.say(format!("Event {i}"), true, cx);
        }
    });
    open_tab(cx, "bottom.Events");
    wait_until(cx, |cx| cx.find(("events.row", 0usize)).is_some());
    assert!(
        cx.find(("events.row", 79usize)).is_none(),
        "off-screen event row should stay unmounted"
    );

    for _ in 0..12 {
        if cx.find(("events.row", 79usize)).is_some() {
            break;
        }
        scroll_down(cx, "events.list", 500.);
    }
    assert!(cx.find(("events.row", 79usize)).is_some());
    assert!(cx.find(("events.row", 0usize)).is_none());
}

#[gpui_kit::test]
fn processes_log_virtualizes_off_screen_lines(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "main");
        let lines: String = (0..200).map(|i| format!("line {i}\n")).collect();
        fs::write(main.join("lines.txt"), lines).unwrap();
        let command = if cfg!(windows) {
            "type lines.txt"
        } else {
            "cat lines.txt"
        };
        let def = Definition {
            name: "burst".into(),
            command: command.into(),
            ..Default::default()
        };
        processes::save(&sb.state, &main, &def).unwrap();
    });
    cx.simulate_resize(size(px(1000.), px(420.)));
    let main = cx.sb.path("repos/main").display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(main), cx));
    open_tab(cx, "bottom.Processes");
    wait_until(cx, |cx| cx.find("processes.row.burst").is_some());
    cx.click("processes.row.burst");
    wait_until(cx, |cx| cx.find("processes.start").is_some());
    cx.click("processes.start");
    wait_until(cx, |cx| {
        label(cx, "processes.state").as_deref() == Some("Exited with 0")
            && cx.find(("processes.log.line", 0usize)).is_some()
    });
    assert!(
        cx.find(("processes.log.line", 199usize)).is_none(),
        "off-screen process log line should stay unmounted"
    );

    for _ in 0..12 {
        if cx.find(("processes.log.line", 199usize)).is_some() {
            break;
        }
        scroll_down(cx, "processes.log", 600.);
    }
    assert!(cx.find(("processes.log.line", 199usize)).is_some());
    assert!(cx.find(("processes.log.line", 0usize)).is_none());
}

#[gpui_kit::test]
fn mr_list_virtualizes_and_supports_arrow_key_navigation(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        let base_mr = seed.projects[0].mrs[0].clone();
        let base_sha = base_mr.base_sha.clone();
        seed.projects[0].mrs[0].head_sha = base_sha.clone();
        seed.projects[0].pipelines.push(Pipeline {
            id: 150,
            r#ref: "main".into(),
            sha: base_sha,
            status: Status::Failed,
            jobs: vec![],
            source: None,
        });
        for n in 2..=50u64 {
            let mut m = base_mr.clone();
            m.number = n;
            m.title = format!("Change {n}");
            seed.projects[0].mrs.push(m);
        }
    });
    let cx = &mut app;
    cx.simulate_resize(size(px(1100.), px(420.)));
    show(cx, "gitlab");
    open_tab(cx, "tool.MRs");
    wait_until(cx, |cx| cx.find(("mr", 50u64)).is_some());
    assert!(
        cx.find(("mr", 1u64)).is_none(),
        "off-screen MR row should stay unmounted"
    );

    cx.click("mrs.search");
    let mut visited = Vec::new();
    while cx.find("mrs.footer").is_none() {
        let focus = cx.update(|w, cx| w.focused(cx));
        assert!(!visited.contains(&focus), "Tab must reach MR row");
        visited.push(focus);
        cx.press("tab");
    }
    assert_eq!(
        label(cx, "pipeline.explanation").as_deref(),
        Some("The CI pipeline passed.")
    );

    for _ in 0..49 {
        cx.press("down");
    }
    assert!(
        cx.find(("mr", 1u64)).is_some(),
        "Down arrow must scroll off-screen MR into view"
    );
    assert!(cx.find(("mr", 50u64)).is_none());
    assert_eq!(
        label(cx, "pipeline.explanation").as_deref(),
        Some("The CI pipeline failed.")
    );

    cx.press("up");
    assert_eq!(
        label(cx, "pipeline.explanation").as_deref(),
        Some("The CI pipeline passed.")
    );
}

#[gpui_kit::test]
fn pipelines_list_virtualizes_and_expands_scrolled_row(cx: &mut TestAppContext) {
    let (mut app, _forge, _seed) = open_forge_setup(cx, |_, _, seed| {
        let gl_sha = seed.projects[0].pipelines[0].sha.clone();
        for id in 101..=119u64 {
            seed.projects[0].pipelines.push(Pipeline {
                id,
                r#ref: "main".into(),
                sha: gl_sha.clone(),
                status: Status::Success,
                jobs: vec![],
                source: None,
            });
        }
        let gh_sha = seed.projects[1].pipelines[0].sha.clone();
        for id in 201..=219u64 {
            seed.projects[1].pipelines.push(Pipeline {
                id,
                r#ref: "main".into(),
                sha: gh_sha.clone(),
                status: Status::Success,
                jobs: vec![],
                source: None,
            });
        }
    });
    let cx = &mut app;
    cx.simulate_resize(size(px(1100.), px(420.)));
    show(cx, "gitlab");
    open_tab(cx, "bottom.Pipelines");
    wait_until(cx, |cx| cx.find("pipelines.project.all").is_some());
    cx.click("pipelines.project.all");
    wait_until(cx, |cx| cx.find(("pipeline", 219u64)).is_some());
    assert!(
        cx.find(("pipeline", 100u64)).is_none(),
        "off-screen pipeline row should stay unmounted"
    );

    let body = cx.find("pipelines.body").unwrap().bounds();
    for _ in 0..15 {
        if cx
            .find(("pipeline", 100u64))
            .is_some_and(|e| e.bounds().bottom() <= body.bottom())
        {
            break;
        }
        scroll_down(cx, "pipelines.body", 400.);
    }
    assert!(cx.find(("pipeline", 100u64)).is_some());
    assert!(cx.find(("pipeline", 219u64)).is_none());

    click_in(cx, ("pipeline", 100u64), "toggle");
    wait_until(cx, |cx| cx.find(("jobs", 100u64)).is_some());
}

#[gpui_kit::test]
fn chat_list_virtualizes_scrolls_to_selected_and_confirms_delete(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let main = repo(sb, "main");
        claude(sb, &detached_core::testutil::claude::fake());
        for i in 0..60u64 {
            past(
                sb,
                &main,
                &format!("c{i}"),
                &format!("Chat {i}"),
                60 * (i + 1),
            );
        }
    });
    cx.simulate_resize(size(px(1000.), px(420.)));
    open_tab(cx, "tab.chats");
    wait_until(cx, |cx| cx.find(("chats.more", 0usize)).is_some());
    cx.click(("chats.more", 0usize));
    wait_until(cx, |cx| cx.find(("chats.past", 5usize)).is_some());
    assert!(
        cx.find(("chats.past", 59usize)).is_none(),
        "off-screen past chat should stay unmounted"
    );

    let open_count = (0usize..5)
        .take_while(|&i| cx.find(("chats.open", i)).is_some())
        .count();
    for _ in 0..(1 + open_count + 41) {
        cx.press("down");
    }
    assert!(
        cx.find(("chats.past", 40usize)).is_some(),
        "Down arrow must scroll off-screen chat into view"
    );
    assert!(cx.find(("chats.past", 0usize)).is_none());

    cx.press("backspace");
    assert!(
        cx.find(("chats.confirm", 40usize)).is_some(),
        "delete confirm card must render on scrolled virtualized row"
    );
    cx.press("escape");
    assert!(cx.find(("chats.confirm", 40usize)).is_none());
    assert!(cx.find(("chats.past", 40usize)).is_some());
}

#[gpui_kit::test]
fn plugin_table_virtualizes_fixes_empty_row_height_and_supports_arrow_keys(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "api");
        let bin = sb.path("bin");
        fs::create_dir(&bin).unwrap();
        fs::copy(
            detached_core::testutil::fake_pg(),
            bin.join(format!("pg-dev{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
        let mut rows = vec![json!({})];
        for i in 1..50 {
            rows.push(json!({"name": format!("db-{i}"), "owner": format!("op-{i}")}));
        }
        fs::write(bin.join("dbs.json"), json!(rows).to_string()).unwrap();
        let old = sb.state.env().path.clone();
        let mut env = sb.state.env.write().unwrap();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
        drop(env);
        let plugin = sb.path("local-postgres");
        fs::create_dir(&plugin).unwrap();
        fs::write(
            plugin.join("plugin.toml"),
            r#"detached = 1
id = "local-postgres"
name = "Local Postgres"

[[tabs]]
id = "databases"
title = "Databases"
source = ["pg-dev", "list", "--json"]
columns = [["name", "Database"], ["owner", "Owner"]]
"#,
        )
        .unwrap();
    });
    app.update(|_, cx| detached_app::settings::open(cx, "plugins"));
    wait_until(&mut app, |cx| cx.find("plugins.add.global").is_some());
    let plugin = app.sb.path("local-postgres");
    app.click("plugins.add.global");
    wait_until(&mut app, |_| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(move |_| Some(vec![plugin]));
    wait_until(&mut app, |_| cx.has_pending_prompt());
    app.simulate_prompt_answer("Allow");
    wait_until(&mut app, |cx| {
        cx.find("plugins.disable.local-postgres").is_some()
            && cx.find("plugins.review.local-postgres").is_none()
    });
    app.update(|_, cx| detached_app::settings::close(cx));

    app.simulate_resize(size(px(1000.), px(420.)));
    wait_until(&mut app, |cx| {
        cx.find("rail.plugin.local-postgres.databases").is_some()
    });
    app.click("rail.plugin.local-postgres.databases");
    wait_until(&mut app, |cx| cx.find("plugin.row.0").is_some());

    let row0 = app.find("plugin.row.0").unwrap().bounds();
    assert!(
        row0.size.height >= px(20.) && row0.size.height <= px(30.),
        "empty row 0 must keep fixed control height: {row0:?}"
    );
    assert!(
        app.find("plugin.row.49").is_none(),
        "off-screen plugin row should stay unmounted"
    );

    app.click("plugin.row.0");
    assert_eq!(app.find("plugin.row.0").unwrap().selected(), Some(true));
    for _ in 0..49 {
        app.press("down");
    }
    assert_eq!(
        app.find("plugin.row.49").and_then(|e| e.selected()),
        Some(true),
        "Down arrow must scroll off-screen plugin row into view and select it"
    );
    assert!(app.find("plugin.row.0").is_none());

    app.press("up");
    assert_eq!(
        app.find("plugin.row.48").and_then(|e| e.selected()),
        Some(true)
    );
}
