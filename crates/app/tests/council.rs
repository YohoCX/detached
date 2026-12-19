use std::fs;
use std::path::Path;

use crate::common::*;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    ClipboardItem, ElementId, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext, point,
    px,
};
use kernel::doc::Doc;

fn copy_round(repo: &Path, name: &str) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../core/tests/fixtures/revmux")
        .join(name);
    let dest = repo.join(".revmux/tasks").join(name);
    fs::create_dir_all(dest.join("input")).unwrap();
    fs::create_dir_all(dest.join("stages")).unwrap();
    for name in [
        "manifest.json",
        "findings.json",
        "events.jsonl",
        "input/scope.md",
        "stages/1-found.json",
        "stages/2-synthesized.json",
        "stages/3-verified.json",
    ] {
        if source.join(name).exists() {
            fs::copy(source.join(name), dest.join(name)).unwrap();
        }
    }
}

fn split_council_list(app: &mut TestApp) {
    open_tab(app, "tab.council");
    app.update(|w, _| w.resize(gpui_kit::size(px(2400.), px(900.))));
    settle(app);
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitRight"));
    settle(app);
}

fn open_round(app: &mut TestApp, task: &str, round: &str) {
    wait_until(app, |cx| cx.find(format!("council.task.{task}")).is_some());
    let repo = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::Council {
                repo,
                task: task.into(),
                round: round.into(),
            },
            cx,
        )
    });
    settle(app);
}

fn diff_line(app: &mut VisualTestContext, side: &'static str, line: usize) -> Option<String> {
    app.update(|w, cx| {
        w.render_frame(cx);
        w.find_all("source")
            .into_iter()
            .filter(|e| e.path().contains(&ElementId::from((side, line - 1))))
            .find_map(|e| e.label().map(Into::into))
    })
}

fn switch_diff_modes(app: &mut VisualTestContext, line: usize) {
    app.update(|w, cx| {
        w.scroll(
            "council.findings.detail",
            ScrollDelta::Pixels(point(px(0.), px(-5000.))),
            cx,
        )
    });
    settle(app);
    wait_until(app, |cx| diff_line(cx, "old", line).is_some());
    app.update(|w, cx| {
        w.render_frame(cx);
        let old = w
            .within(("old", line - 1))
            .find(("line", line - 1))
            .bounds();
        let new = w
            .within(("new", line - 1))
            .find(("line", line - 1))
            .bounds();
        let pane = w.find("council.diff").bounds();
        assert!(new.origin.x > old.origin.x);
        assert!(new.origin.x < pane.origin.x + pane.size.width);
    });
    app.update(|w, cx| w.within("diff.mode").click(1usize, cx));
    settle(app);
    assert!(diff_line(app, "old", line).is_none());
    assert!(diff_line(app, "new", line).is_some());
    app.update(|w, cx| w.within("diff.mode").click(0usize, cx));
    wait_until(app, |cx| diff_line(cx, "old", line).is_some());
}

#[gpui_kit::test]
fn round_shows_four_degraded_participants(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "foundation-8-watcher/02-after-fix");
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "02-after-fix");
    wait_until(&mut app, |cx| {
        cx.find(("council.participant", 3usize)).is_some()
    });
    for i in 0..4usize {
        let row = app.find(("council.participant", i)).unwrap();
        assert!(row.label().unwrap().contains("degraded"));
        assert!(row.label().unwrap().contains("exited 1"));
    }
    assert!(
        matches!(app.workspace(|w, _| w.shown().cloned()), Some(Doc::Council { round, .. }) if round == "02-after-fix")
    );
}

#[gpui_kit::test]
fn finding_location_opens_a_diff_in_the_run(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let text = (1..=300).map(|i| format!("line {i}\n")).collect::<String>();
        fs::create_dir_all(repo.join("crates/core/src")).unwrap();
        sb.commit(&repo, "crates/core/src/watch.rs", &text, "watcher");
        fs::write(
            repo.join("crates/core/src/watch.rs"),
            text.replace("line 20\n", "changed line 20\n")
                .replace("line 228\n", "changed line 228\n"),
        )
        .unwrap();
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        cx.find("council.location.bugs+impl-2").is_some()
    });
    app.click("council.location.bugs+impl-2");
    wait_until(&mut app, |cx| current_line(cx).contains("changed line 228"));
    assert_eq!(
        app.find("council.diff.range").unwrap().label(),
        Some("Archive has no pinned revisions. Diff: HEAD → working tree.")
    );
    assert_eq!(
        app.find("diff.pill").unwrap().label(),
        Some("HEAD ↔ Working tree")
    );
    assert!(app.find("council.diff").is_some());
    assert!(app.find("council.run").is_some());
    switch_diff_modes(&mut app, 229);
}

#[gpui_kit::test]
fn finding_diff_shows_the_reviewed_commits_once_they_resolve(cx: &mut TestAppContext) {
    let mut range = None;
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let text = (1..=300).map(|i| format!("line {i}\n")).collect::<String>();
        fs::create_dir_all(repo.join("crates/core/src")).unwrap();
        let a = sb.commit(&repo, "crates/core/src/watch.rs", &text, "before");
        let b = sb.commit(
            &repo,
            "crates/core/src/watch.rs",
            &text.replace("line 228\n", "reviewed line 228\n"),
            "reviewed",
        );
        sb.commit(&repo, "crates/core/src/watch.rs", &text, "later");
        fs::write(repo.join("crates/core/src/watch.rs"), "working tree\n").unwrap();
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
        let findings =
            repo.join(".revmux/tasks/foundation-8-watcher/03-after-fix-retry/findings.json");
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&findings).unwrap()).unwrap();
        let finding = data["findings"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|f| f["id"] == "bugs+impl-2")
            .unwrap();
        finding["body"] = "[Open reviewed code](crates/core/src/watch.rs#L228)".into();
        fs::write(findings, serde_json::to_vec(&data).unwrap()).unwrap();
        fs::write(
            repo.join(".revmux/tasks/foundation-8-watcher/03-after-fix-retry/input/scope.md"),
            "git diff reviewed-a..reviewed-b",
        )
        .unwrap();
        range = Some((a, b));
    });
    let (a, b) = range.unwrap();
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        cx.find("council.location.bugs+impl-2").is_some()
    });
    app.click("council.location.bugs+impl-2");
    wait_until(&mut app, |cx| {
        cx.find("diff.pill")
            .and_then(|e| e.label().map(String::from))
            == Some("HEAD ↔ Working tree".into())
    });
    let repo = app.sb.path("repos/reviewed");
    app.sb.git(&repo, &["tag", "reviewed-a", &a]);
    app.sb.git(&repo, &["tag", "reviewed-b", &b]);
    open_tab(&mut app, "tab.council");
    app.click("council.refresh");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        current_line(cx).contains("reviewed line 228")
    });
    assert_eq!(
        app.find("council.diff.range").unwrap().label(),
        Some(format!("Reviewed range: {a}..{b}").as_str())
    );
    assert_eq!(
        app.find("diff.pill").unwrap().label(),
        Some(format!("{} ↔ {}", &a[..10], &b[..10]).as_str())
    );
    assert_eq!(diff_line(&mut app, "old", 228).as_deref(), Some("line 228"));
    assert_eq!(
        diff_line(&mut app, "new", 228).as_deref(),
        Some("reviewed line 228")
    );
    switch_diff_modes(&mut app, 229);
    let link = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == "Open reviewed code")
                .map(|t| t.bounds())
        })
    };
    wait_until(&mut app, |cx| link(cx).is_some());
    let bounds = link(&mut app).unwrap();
    let at = point(bounds.left() + px(3.), bounds.center().y)
        - app.find("markdown").unwrap().bounds().origin;
    app.update(|w, cx| w.click_at("markdown", at, cx));
    wait_until(&mut app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state").into_iter().any(|e| {
                e.path().contains(&ElementId::from("viewer.code"))
                    && e.value()
                        .is_some_and(|text| text.contains("reviewed line 228"))
            })
        })
    });
    assert!(
        app.workspace(|w, _| matches!(w.shown(), Some(Doc::File(loc))
        if loc.rev.as_deref() == Some(&b) && loc.path == "crates/core/src/watch.rs"
            && loc.line == Some(228)))
    );
}

#[gpui_kit::test]
fn repo_switch_and_refresh_load_the_selected_repos_rounds(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        repo(sb, "empty");
        let reviewed = repo(sb, "reviewed");
        copy_round(&reviewed, "agent-host-plan/15-after-fix");
    });
    let empty = app.sb.path("repos/empty").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(empty), cx));
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| {
        let Some(repo) = cx.workspace(|w, _| w.current().map(String::from)) else {
            return false;
        };
        cx.update(|_, cx| kernel::council::rounds(cx, &repo).read(cx).value.is_some())
    });
    assert!(app.find("council.task.agent-host-plan").is_none());
    let reviewed = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(reviewed), cx));
    wait_until(&mut app, |cx| {
        cx.find("council.task.agent-host-plan").is_some()
    });
    assert!(
        app.find("council.task.agent-host-plan")
            .unwrap()
            .label()
            .unwrap()
            .contains("agent-host-plan · 1 rounds")
    );
    let repo = app.sb.path("repos/reviewed");
    copy_round(&repo, "foundation-8-watcher/02-after-fix");
    app.click("council.refresh");
    wait_until(&mut app, |cx| {
        cx.find("council.task.foundation-8-watcher").is_some()
    });
}

#[gpui_kit::test]
fn set_aside_findings_are_folded_and_show_their_verdict(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let dir = repo.join(".revmux/tasks/task/round");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("report.json"), r#"{"sources":{},"findings":[],"immaterial":[{"id":"aside","file":"README.md","line":1,"severity":"minor","title":"Wording","body":"Already clear","verdict":"immaterial"}]}"#).unwrap();
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "task", "round");
    wait_until(&mut app, |cx| cx.find("council.setAside").is_some());
    assert!(app.find("council.finding.aside").is_none());
    app.click("council.setAside");
    assert!(
        app.find("council.finding.aside")
            .unwrap()
            .label()
            .unwrap()
            .contains("immaterial")
    );
    app.click("council.setAside");
    assert!(app.find("council.finding.aside").is_none());
}

#[gpui_kit::test]
fn failed_refresh_is_shown_beside_cached_rounds_and_findings(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
    });
    split_council_list(&mut app);
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    let repo = app.sb.path("repos/reviewed").display().to_string();
    let rounds = app.update(|_, cx| kernel::council::rounds(cx, &repo));
    wait_until(&mut app, |cx| {
        cx.find("council.finding.bugs+impl-2").is_some()
            && cx.update(|_, cx| {
                let rounds = rounds.read(cx);
                !rounds.loading()
                    && rounds.value.as_ref().is_some_and(|r| {
                        r.runs.iter().any(|run| {
                            run.task == "foundation-8-watcher"
                                && run.round == "03-after-fix-retry"
                                && run.findings.iter().any(|f| f.id == "bugs+impl-2")
                        })
                    })
            })
    });
    let tasks = app.sb.path("repos/reviewed/.revmux/tasks");
    fs::rename(&tasks, tasks.with_file_name("tasks-backup")).unwrap();
    fs::write(&tasks, "not a directory").unwrap();
    app.click("council.refresh");
    wait_until(&mut app, |cx| {
        cx.find("council.list.stale").is_some() && cx.find("council.stale").is_some()
    });
    let error = app.update(|_, cx| rounds.read(cx).error.clone().unwrap());
    for id in ["council.list.stale", "council.stale"] {
        assert_eq!(app.find(id).unwrap().label(), Some(error.as_str()));
    }
    assert!(app.find("council.task.foundation-8-watcher").is_some());
    assert!(app.find("council.finding.bugs+impl-2").is_some());
}

#[gpui_kit::test]
fn finding_location_reveals_the_line_in_a_conflict_editor(cx: &mut TestAppContext) {
    use detached_core::git::runner::{Kind, Opts, run};

    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let path = "crates/core/src/watch.rs";
        let text = (1..=300).map(|i| format!("line {i}\n")).collect::<String>();
        fs::create_dir_all(repo.join("crates/core/src")).unwrap();
        sb.commit(&repo, path, &text, "watcher");
        sb.git(&repo, &["switch", "-qc", "side"]);
        sb.commit(&repo, path, &text.replace("line 290\n", "side\n"), "side");
        sb.git(&repo, &["switch", "-q", "main"]);
        sb.commit(&repo, path, &text.replace("line 290\n", "main\n"), "main");
        run(
            &sb.state.env(),
            &repo,
            &["merge", "side"],
            Kind::Write,
            Opts::default(),
        )
        .unwrap();
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        cx.find("council.location.bugs+impl-2").is_some()
    });
    app.click("council.location.bugs+impl-2");
    wait_until(&mut app, |cx| cx.find("viewer.conflict").is_some());
    app.press("shift-end");
    app.press("secondary-c");
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("line 228")
    );
}

#[gpui_kit::test]
fn dock_lists_tasks_and_history_findings_open_selected_findings(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "agent-host-plan/15-after-fix");
        copy_round(&repo, "agent-host-plan/16-codex");
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| {
        cx.find("council.task.agent-host-plan").is_some()
    });
    assert!(
        app.find("council.task.agent-host-plan")
            .unwrap()
            .label()
            .unwrap()
            .contains("2 rounds")
    );
    assert!(app.find(("council.round", 0usize)).is_none());
    assert!(app.find("council.collapse.agent-host-plan").is_none());
    app.click("council.task.agent-host-plan");
    wait_until(&mut app, |cx| {
        cx.find("council.task.round.16-codex").is_some()
    });
    assert!(
        matches!(app.workspace(|w, _| w.shown().cloned()), Some(Doc::CouncilTask { task, .. }) if task == "agent-host-plan")
    );
    app.click("council.task.round.15-after-fix");
    app.click("council.task.finding.15-after-fix.risk-1");
    wait_until(&mut app, |cx| cx.find("council.findings").is_some());
    assert!(
        matches!(app.workspace(|w, _| w.shown().cloned()), Some(Doc::Council { round, .. }) if round == "15-after-fix")
    );
    let repo = app.sb.path("repos/reviewed").display().to_string();
    let key = format!("council.selection.{repo}.agent-host-plan.15-after-fix");
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)),
        Some("risk-1".into())
    );
    assert!(app.find("council.diff").is_some());
}

#[gpui_kit::test]
fn round_modes_remember_and_flow_selects_a_finding(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "agent-host-plan/16-codex");
        copy_round(&repo, "agent-host-plan/15-after-fix");
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "16-codex");
    wait_until(&mut app, |cx| cx.find("council.findings").is_some());
    app.update(|w, cx| w.within("council.modes").click(0usize, cx));
    settle(&app);
    assert!(app.find("council.flow").is_some());
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<usize>("council.mode", cx)),
        Some(0)
    );
    app.update(|w, cx| w.within("council.modes").click(1usize, cx));
    settle(&app);
    assert!(app.find("council.timeline.lane.fit").is_some());
    assert!(app.find("council.timeline.lane.merge").is_some());
    assert!(app.find("council.timeline.lane.verify").is_some());
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "15-after-fix");
    wait_until(&mut app, |cx| cx.find("council.timeline").is_some());
    assert!(app.find("council.findings").is_none());
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "16-codex");
    app.update(|w, cx| w.within("council.modes").click(0usize, cx));
    settle(&app);
    app.click("council.flow.1.risk-1");
    assert!(app.find("council.findings").is_some());
    let repo = app.sb.path("repos/reviewed").display().to_string();
    let key = format!("council.selection.{repo}.agent-host-plan.16-codex");
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)),
        Some("risk-1".into())
    );
}

#[gpui_kit::test]
fn refresh_replaces_a_removed_selection_and_clears_empty_details(cx: &mut TestAppContext) {
    let write = |repo: &Path, ids: &[&str]| {
        let dir = repo.join(".revmux/tasks/task/round");
        fs::create_dir_all(&dir).unwrap();
        let findings: Vec<_> = ids
            .iter()
            .map(|id| {
                serde_json::json!({
                    "id": id, "title": id, "body": format!("Body {id}"),
                    "file": "README.md", "line": 1, "severity": "major"
                })
            })
            .collect();
        fs::write(
            dir.join("report.json"),
            serde_json::json!({"sources": {}, "findings": findings}).to_string(),
        )
        .unwrap();
    };
    let mut app = open_app_with(cx, |sb| write(&repo(sb, "reviewed"), &["first", "second"]));
    split_council_list(&mut app);
    open_round(&mut app, "task", "round");
    wait_until(&mut app, |cx| cx.find("council.finding.second").is_some());
    app.click("council.finding.second");
    let repo = app.sb.path("repos/reviewed");
    let key = format!("council.selection.{}.task.round", repo.display());
    let body = |app: &mut gpui_kit::VisualTestContext, value: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| t.text().contains(value))
        })
    };
    wait_until(&mut app, |cx| body(cx, "Body second"));
    write(&repo, &["first"]);
    app.click("council.refresh");
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)) == Some("first".into())
    });
    wait_until(&mut app, |cx| body(cx, "Body first"));
    assert!(!body(&mut app, "Body second"));
    assert!(app.find("council.diff").is_some());
    write(&repo, &[]);
    app.click("council.refresh");
    wait_until(&mut app, |cx| cx.find("council.diff").is_none());
    assert!(app.find("markdown").is_none());
    assert!(!body(&mut app, "Body first"));
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)),
        None
    );
}

#[gpui_kit::test]
fn flow_shows_verified_findings_without_synthesis(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "agent-host-plan/16-codex");
        let dir = repo.join(".revmux/tasks/agent-host-plan/16-codex");
        fs::remove_file(dir.join("stages/2-synthesized.json")).unwrap();
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "16-codex");
    wait_until(&mut app, |cx| cx.find("council.findings").is_some());
    app.update(|w, cx| w.within("council.modes").click(0usize, cx));
    settle(&app);
    assert!(app.find("council.flow.1.risk-1").is_some());
    assert!(app.find("council.flow.3.risk-1").is_some());
    app.update(|w, cx| {
        w.scroll(
            "council.flow.1.risk-1",
            ScrollDelta::Pixels(point(px(-2000.), px(0.))),
            cx,
        )
    });
    settle(&app);
    app.click("council.flow.3.risk-1");
    assert!(app.find("council.findings").is_some());
    let key = format!(
        "council.selection.{}.agent-host-plan.16-codex",
        app.sb.path("repos/reviewed").display()
    );
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)),
        Some("risk-1".into())
    );
}

#[gpui_kit::test]
fn unchanged_finding_diff_supports_both_modes(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let text = (1..=300).map(|i| format!("line {i}\n")).collect::<String>();
        fs::create_dir_all(repo.join("crates/core/src")).unwrap();
        let a = sb.commit(&repo, "crates/core/src/watch.rs", &text, "watcher");
        let b = sb.commit(&repo, "unrelated", "change", "unrelated");
        fs::write(repo.join("crates/core/src/watch.rs"), "working tree\n").unwrap();
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
        fs::write(
            repo.join(".revmux/tasks/foundation-8-watcher/03-after-fix-retry/input/scope.md"),
            format!("git diff {a}..{b}"),
        )
        .unwrap();
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        cx.find("council.location.bugs+impl-2").is_some()
    });
    app.click("council.location.bugs+impl-2");
    switch_diff_modes(&mut app, 229);
}

#[gpui_kit::test]
fn long_findings_stay_in_their_column_and_columns_scroll_independently(cx: &mut TestAppContext) {
    let title = "A finding title that extends far beyond the list column ".repeat(10);
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let dir = repo.join(".revmux/tasks/task/round");
        fs::create_dir_all(&dir).unwrap();
        let findings: Vec<_> = (0..40)
            .map(|i| {
                serde_json::json!({
                    "id": format!("finding-{i}"), "title": title,
                    "body": "Detail paragraph.\n\n".repeat(80),
                    "file": "a/very/long/path/that/exceeds/the/list/column/README.md",
                    "line": 1, "severity": "major"
                })
            })
            .collect();
        fs::write(
            dir.join("report.json"),
            serde_json::json!({"sources": {}, "findings": findings}).to_string(),
        )
        .unwrap();
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "task", "round");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.finding-0").is_some()
    });
    let row = app.find("council.finding.finding-0").unwrap();
    assert!(row.label().unwrap().contains(&title));
    let list = app.find("council.findings.list").unwrap().bounds();
    let detail = app.find("council.findings.detail").unwrap().bounds();
    assert!(row.bounds().right() <= list.right());
    assert!(list.right() <= detail.origin.x);
    assert!(row.bounds().size.height < px(100.));
    let before = app.find("council.diff").unwrap().bounds();
    let down = ScrollDelta::Pixels(point(px(0.), px(-5000.)));
    app.update(|w, cx| w.scroll("council.findings.list", down, cx));
    settle(&app);
    assert_eq!(app.find("council.diff").unwrap().bounds(), before);
    let row = app.find("council.finding.finding-39").unwrap().bounds();
    app.update(|w, cx| w.scroll("council.findings.detail", down, cx));
    settle(&app);
    assert_eq!(
        app.find("council.finding.finding-39").unwrap().bounds(),
        row
    );
    assert_eq!(
        app.find("council.diff").unwrap().bounds(),
        before,
        "the diff has its own pane"
    );
}

#[gpui_kit::test]
fn task_history_orders_rounds_expands_fates_and_remembers_expansion(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        for round in ["01", "02", "03", "04"] {
            copy_round(&repo, &format!("thread-history/{round}"));
        }
        let scope = repo.join(".revmux/tasks/thread-history/04/input/scope.md");
        fs::write(scope, "git diff HEAD~1..HEAD").unwrap();
        sb.commit(&repo, "fix.txt", "fix\n", "fix");
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| {
        cx.find("council.task.thread-history").is_some()
    });
    app.click("council.task.thread-history");
    wait_until(&mut app, |cx| cx.find("council.task.round.04").is_some());
    assert_eq!(
        app.find("council.task.header").unwrap().label(),
        Some("thread-history · 4 rounds · majors 1 → 1")
    );
    let mut previous = px(-1.);
    for (round, counts) in [
        ("04", "1C 1M 1m"),
        ("03", "1C 0M 1m"),
        ("02", "0C 1M 1m"),
        ("01", "0C 1M 0m"),
    ] {
        let row = app.find(format!("council.task.round.{round}")).unwrap();
        assert!(row.bounds().origin.y > previous);
        previous = row.bounds().origin.y;
        assert_eq!(
            app.find(format!("council.task.bar.{round}"))
                .unwrap()
                .label(),
            Some(counts)
        );
    }
    assert!(app.find("council.task.chart").is_none());
    assert!(
        app.find("council.task.fix.04")
            .unwrap()
            .label()
            .unwrap()
            .contains("1 insertion(+)")
    );
    assert!(app.find("council.task.fix.03").is_none());
    for (round, finding, fate) in [
        ("01", "a", "returned in 04"),
        ("02", "c", "→ fixed 04"),
        ("04", "a4", "→ still open"),
    ] {
        app.click(format!("council.task.round.{round}"));
        assert!(
            app.find(format!("council.task.finding.{round}.{finding}"))
                .unwrap()
                .label()
                .unwrap()
                .ends_with(fate)
        );
    }
    let repo = app.sb.path("repos/reviewed").display().to_string();
    let key = format!("council.expanded.{repo}.thread-history.01");
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<bool>(&key, cx)),
        Some(true)
    );
    let tab = format!("doc.council-task.{repo}.thread-history");
    app.update(|w, cx| w.within(tab).click("tab.close", cx));
    settle(&app);
    let config = app.sb.state.config_dir.clone();
    app.update(|_, cx| {
        kernel::ui_state::flush(cx);
        kernel::ui_state::init(&config, cx);
    });
    open_tab(&mut app, "tab.council");
    app.click("council.task.thread-history");
    wait_until(&mut app, |cx| {
        cx.find("council.task.finding.01.a").is_some()
    });
    app.click("council.task.round.01");
    assert!(app.find("council.task.finding.01.a").is_none());
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<bool>(&key, cx)),
        Some(false)
    );
    app.update(|w, cx| w.double_click("council.task.round.03", cx));
    settle(&app);
    assert!(
        matches!(app.workspace(|w, _| w.shown().cloned()), Some(Doc::Council { round, .. }) if round == "03")
    );
    open_tab(&mut app, "tab.council");
    app.click("council.task.thread-history");
    app.click("council.task.open.02");
    settle(&app);
    assert!(
        matches!(app.workspace(|w, _| w.shown().cloned()), Some(Doc::Council { round, .. }) if round == "02")
    );
}

#[gpui_kit::test]
fn task_history_truncates_long_row_fields_and_finding_titles(cx: &mut TestAppContext) {
    let name = "long-round-name-".repeat(10);
    let profile = "long-profile-".repeat(100);
    let title = "Long finding title ".repeat(100);
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let dir = repo.join(".revmux/tasks/task").join(&name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("manifest.json"),
            serde_json::json!({"profile": profile}).to_string(),
        )
        .unwrap();
        fs::write(dir.join("findings.json"), serde_json::json!({"sources": {}, "findings": [{"id": "long", "title": title, "severity": "major"}]}).to_string()).unwrap();
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.task").is_some());
    app.click("council.task.task");
    let id = format!("council.task.round.{name}");
    wait_until(&mut app, |cx| cx.find(id.clone()).is_some());
    let row = app.find(id.clone()).unwrap();
    assert!(row.label().unwrap().contains(&profile));
    let bounds = row.bounds();
    let history = app.find("council.task").unwrap().bounds();
    assert!(bounds.right() <= history.right());
    assert!(bounds.size.height < px(60.));
    let bar = app
        .find(format!("council.task.bar.{name}"))
        .unwrap()
        .bounds();
    assert!(bar.right() <= bounds.right());
    app.click(id);
    let finding = app
        .find(format!("council.task.finding.{name}.long"))
        .unwrap();
    assert!(finding.label().unwrap().contains(&title));
    assert!(finding.bounds().right() <= history.right());
    assert!(finding.bounds().size.height < px(60.));
}

#[test]
fn flow_layout_anchors_edges_in_adjacent_gutters_and_aligns_verdicts() {
    use detached_app::council::flow::layout;
    use detached_core::council;

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/revmux");
    for round in ["agent-host-plan/16-codex"] {
        let run = council::import(&fixtures.join(round)).unwrap();
        for synthesis in [true, false] {
            let mut run = run.clone();
            if !synthesis {
                run.stages.merged_available = false;
                run.stages.merged.clear();
                run.stages.outcomes.clear();
                for lineage in &mut run.stages.lineage {
                    lineage.merged = None;
                }
            }
            for width in [600., 1800.] {
                let graph = layout(&run, width);
                assert!(!graph.edges.is_empty(), "{round}: {:?}", run.warnings);
                assert!(graph.width >= width);
                for edge in &graph.edges {
                    let source = &graph.nodes[edge.source];
                    let target = &graph.nodes[edge.target];
                    assert_eq!(edge.from, source.rect.right());
                    assert_eq!(edge.to, target.rect.left());
                    assert_eq!(target.column, source.column + 1);
                    assert!((edge.to.0 - edge.from.0 - 64.).abs() < 0.001);
                    if target.column == 3 {
                        assert_eq!(source.rect.y, target.rect.y);
                        assert_eq!(edge.from.1, edge.to.1);
                    }
                }
                let raw: Vec<_> = graph.nodes.iter().filter(|n| n.column == 1).collect();
                assert!(raw.windows(2).all(|pair| pair[0].agent <= pair[1].agent));
                for node in graph.nodes.iter().filter(|n| n.column == 0) {
                    let name = &run.participants[node.agent.unwrap()].name;
                    let centers: Vec<_> = raw
                        .iter()
                        .filter(|n| n.finding.as_ref().unwrap().sources.contains(name))
                        .map(|n| n.rect.left().1)
                        .collect();
                    if let (Some(first), Some(last)) = (centers.first(), centers.last()) {
                        assert_eq!(node.rect.left().1, (first + last) / 2.);
                    }
                }
                for node in &graph.nodes {
                    assert!(node.rect.w >= 240.);
                    assert!(node.rect.y + node.rect.h <= graph.height);
                }
            }
        }
    }
}

#[test]
fn timeline_layout_shares_stages_and_keeps_marks_inside_lanes() {
    use detached_app::council::timeline::layout;
    use detached_core::council::{self, Event};
    use ui::theme::graph::{row, timeline_mark};

    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/revmux");
    let mut run = council::import(&fixtures.join("agent-host-plan/16-codex")).unwrap();
    let event = |kind: &str, agent: &str, stage: &str, at: &str| Event {
        kind: kind.into(),
        agent: agent.into(),
        stage: stage.into(),
        at: at.into(),
        text: "Finding details".into(),
    };
    let name = run.participants[0].name.clone();
    run.timeline = vec![
        event("stage", "", "find", "2026-11-13T00:00:00Z"),
        event("findings", &name, "", "2026-11-13T00:00:00Z"),
        event("stage", "", "synthesis", "2026-11-13T00:01:58Z"),
        event("stage", "", "verify", "2026-11-13T00:01:59Z"),
        event("findings", &name, "", "2026-11-13T00:01:59Z"),
        event("findings", &name, "", "2026-11-13T00:02:00Z"),
    ];
    for width in [400., 600., 1800.] {
        let data = layout(&run, width, |s| s.chars().count() as f32 * 8.);
        assert_eq!(
            data.stages
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            ["find", "synthesis", "verify"]
        );
        assert_ne!(data.stages[1].line, data.stages[2].line);
        assert_eq!(data.stages[0].duration, 118_000);
        assert!(data.ticks.len() > 1);
        assert_eq!(data.ticks[0].label, "0");
        assert!(
            data.ticks
                .windows(2)
                .all(|t| t[0].elapsed < t[1].elapsed && t[0].x < t[1].x)
        );
        assert!(
            data.ticks
                .iter()
                .all(|t| t.x >= data.plot_left && t.x <= data.plot_right)
        );
        assert!(data.name_width <= 140.);
        let lane = data.lanes.iter().find(|l| l.name == name).unwrap();
        assert_eq!(lane.diamonds.len(), 2);
        assert_eq!(lane.diamonds[1].events.len(), 2);
        let half_mark = f32::from(timeline_mark()) / 2.;
        for lane in &data.lanes {
            for diamond in &lane.diamonds {
                assert!(diamond.y - half_mark >= lane.y);
                assert!(diamond.y + half_mark <= lane.y + f32::from(row()));
                assert!(diamond.x - half_mark >= data.name_width);
                assert!(diamond.x + half_mark < width);
            }
        }
    }
    run.timeline.truncate(2);
    run.timeline
        .push(event("findings", &name, "", "2026-11-13T00:00:10Z"));
    let short = layout(&run, 600., |s| s.len() as f32 * 8.);
    assert!(short.ticks.iter().any(|t| t.label.ends_with('s')));
}

/// A personal mode with one finder, and roles whose text is `fake_claude`'s script.
fn live_mode(sb: &Sandbox, finder: &str, verifier: &str) {
    let dir = &sb.state.config_dir;
    let mode = "+++\ngraph = [\"find\", \"verify\"]\nverifiers = [\"sonnet\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [("review.md", mode)]);
    let role = |script: &str| format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {script}\n");
    write(
        &dir.join("roles"),
        [("f1.md", role(finder)), ("verifier.md", role(verifier))],
    );
}

#[gpui_kit::test]
fn a_live_review_starts_from_the_council_app_and_ends_with_a_verified_card_whose_images_are_links(
    cx: &mut TestAppContext,
) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        sb.state
            .set_block(
                BLOCK,
                Council {
                    repos: vec![mark],
                    ..Council::default()
                },
            )
            .unwrap();
        let body = "See ![pic](https://x.invalid/a.png) ![old](http://x.invalid/b.png) ![ref][r] <img src=\"https://x.invalid/c.png\">\n\n[r]: https://x.invalid/d.png";
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": body, "file": "a.txt", "line": 1,
            "quote": "let x = 1", "lenses": ["bugs"]}});
        let done = json!({"action": "done", "args": {"nothing_found": false}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {done}"),
            &format!("act {verdict};act {done}"),
        );
    });
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let log = asked.clone();
    app.update(|_, cx| {
        cx.set_global(render::ImageFetch(std::sync::Arc::new(move |url: &str| {
            log.lock().unwrap().push(url.into());
            None
        })))
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.trust").is_some());
    let trust = app
        .find("council.form.trust")
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(trust.starts_with("Trusted (trusted by repo"), "{trust}");
    assert!(
        app.find("council.form.verifier").is_none(),
        "Codex verifies only once it is on"
    );
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    assert_eq!(
        app.find("council.ended").unwrap().label(),
        Some("Ended: done")
    );
    let row = app
        .find(("council.participant.live", 0usize))
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert!(
        row.starts_with("f1 · claude-opus-9 (requested opus) · done · 1 found"),
        "{row}"
    );
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    let card = app
        .find("council.finding.f1-1")
        .unwrap()
        .label()
        .unwrap()
        .to_string();
    assert_eq!(card, "major · confirmed · x is one");
    app.click("council.finding.f1-1");
    settle(&app);
    app.update(|w, cx| w.render_frame(cx));
    assert_eq!(
        *asked.lock().unwrap(),
        Vec::<String>::new(),
        "agent text fetches nothing"
    );
}

#[gpui_kit::test]
fn a_live_finding_defers_reopens_and_is_dismissed_and_the_loop_runs_its_next_round(
    cx: &mut TestAppContext,
) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        let p = Council {
            repos: vec![mark],
            ..Council::default()
        };
        sb.state.set_block(BLOCK, p).unwrap();
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let done = json!({"action": "done", "args": {"nothing_found": false}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1", "same_as": "e1"}});
        live_mode(
            sb,
            &format!("act {finding};act {done}"),
            &format!("act {verdict};act {done}"),
        );
        // The next round is a gate, here on the same roster.
        let modes = sb.state.config_dir.join("modes");
        fs::copy(modes.join("review.md"), modes.join("gate.md")).unwrap();
    });
    let repo = app.sb.path("repos/reviewed");
    let label = |app: &mut VisualTestContext, id: &str| {
        app.find(id.to_string())
            .and_then(|e| e.label().map(String::from))
    };
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| {
        label(cx, "council.mark.f1-1").as_deref() == Some("confirmed · open")
    });
    // A row's hover offers Fix… and Dismiss…, which opens the reason in the detail.
    let shown = |app: &mut VisualTestContext, id: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.try_find(id.to_string()).is_some_and(|e| e.visible())
        })
    };
    assert!(!shown(&mut app, "council.row.fix.f1-1"));
    app.update(|w, cx| w.hover("council.finding.f1-1", cx));
    assert!(shown(&mut app, "council.row.fix.f1-1") && !shown(&mut app, "council.mark.f1-1"));
    app.click("council.row.dismiss.f1-1");
    wait_until(&mut app, |cx| cx.find("council.dismiss.confirm").is_some());
    app.update(|_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("clipboard sentinel".into()))
    });
    app.click("council.defer");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref() == Some("new · deferred")
    });
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("clipboard sentinel"),
    );
    app.click("council.defer.copy");
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref()
            .map(|t| t.split(" Deferred").next().unwrap().to_string()),
        Some("| x is one | `a.txt:1` | It is one.".into())
    );
    assert_eq!(
        app.sb.git(&repo, &["status", "--porcelain"]),
        "",
        "Defer writes nothing"
    );
    assert!(!repo.join("docs/TECHDEBT.md").exists());
    app.click("council.reopen");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref() == Some("new · open")
    });

    let doc = Doc::CouncilTask {
        repo: repo.display().to_string(),
        task: "feat".into(),
    };
    app.workspace(|w, cx| w.show(doc.clone(), cx));
    wait_until(&mut app, |cx| {
        label(cx, "council.task.loop").as_deref() == Some("Loop goes on: 1 major or critical open")
    });
    app.click("council.task.next");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| {
        label(cx, "council.compare").is_some_and(|c| {
            c.ends_with(": 0 new, 1 still open, 0 dismissed before, 0 fixed, 0 not raised")
        })
    });
    app.click("council.finding.f1-1");
    app.click("council.dismiss");
    app.input("the caller checks the bound");
    // The detail is short in the test's window, and its rows wrap with the platform's font.
    let bottom =
        |app: &mut VisualTestContext, id: &str| app.find(id.to_string()).unwrap().bounds().bottom();
    let dy =
        bottom(&mut app, "council.findings.detail") - bottom(&mut app, "council.dismiss.confirm");
    let delta = ScrollDelta::Pixels(point(px(0.), dy));
    app.update(|w, cx| w.scroll("council.findings.detail", delta, cx));
    settle(&app);
    app.click("council.dismiss.confirm");
    wait_until(&mut app, |cx| {
        label(cx, "council.disposition").as_deref()
            == Some("still open · dismissed: the caller checks the bound")
    });
    app.workspace(|w, cx| w.show(doc, cx));
    wait_until(&mut app, |cx| {
        label(cx, "council.task.loop").as_deref()
            == Some("Loop stops: no major or critical is open")
    });
    assert!(app.find("council.task.next").is_none());
}

#[gpui_kit::test]
fn the_stats_page_shows_dispositions(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/council");
        for task in fs::read_dir(&source).unwrap() {
            for run in fs::read_dir(task.unwrap().path()).unwrap() {
                let run = run.unwrap().path();
                let rel = run.strip_prefix(&source).unwrap();
                let dest = repo.join(".git/detached/council").join(rel);
                fs::create_dir_all(&dest).unwrap();
                fs::copy(run.join("events.jsonl"), dest.join("events.jsonl")).unwrap();
            }
        }
    });
    let label = |app: &mut VisualTestContext, id: &str| {
        app.find(id.to_string())
            .and_then(|e| e.label().map(String::from))
    };
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.feat").is_some());
    app.click("council.list.stats");
    wait_until(&mut app, |cx| cx.find("council.stats.role.bugs").is_some());
    assert_eq!(
        label(&mut app, "council.stats.role.bugs").as_deref(),
        Some("bugs · 2 raised · 50% fixed · 50% dismissed"),
    );
    assert_eq!(
        label(&mut app, "council.stats.verifier.opus").as_deref(),
        Some("opus · 2 judged · 0% fixed · 0% dismissed"),
    );
    assert_eq!(
        label(&mut app, "council.stats.suggestion").as_deref(),
        Some("No change to suggest: none has five findings or more behind it.")
    );
    app.click("council.stats.role.bugs.details");
    for (i, expected) in [
        "0 deferred",
        "0 open",
        "0 set aside",
        "1.5 M tokens per fix",
        "1 confirmed by verify and then dismissed",
    ]
    .into_iter()
    .enumerate()
    {
        let metric = app.find(("council.stats.metric", i)).unwrap();
        assert_eq!(metric.label(), Some(expected));
    }
    assert_eq!(
        label(&mut app, "council.stats.reason").as_deref(),
        Some("Most frequent dismissal reason: the name is the API's"),
    );
    app.click("council.stats.role.bugs.details");
    assert!(app.find(("council.stats.metric", 3usize)).is_none());
    assert!(app.find("council.stats.reason").is_none());
}

/// A live review's mode, the Fix's re-check mode, and roles whose text is the fake's script; the
/// re-check seats `bugs` beside the finder, which `quiet` makes report nothing.
fn fix_mode(sb: &Sandbox) {
    use serde_json::json;
    let finding = json!({"action": "report_finding", "args": {"severity": "major",
        "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
        "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
    let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
        "verdict": "confirmed", "quote": "let x = 1"}});
    live_mode(
        sb,
        &format!("act {finding};act {DONE}"),
        &format!("act {verdict};act {DONE}"),
    );
    let recheck = "+++\ngraph = [\"find\", \"verify\", \"gate\"]\nverifiers = [\"sonnet\"]\nblock = [\"critical\", \"major\"]\n[[seat]]\nrole = \"bugs\"\nmodel = \"opus\"\n+++\nRe-check it.\n";
    write(
        &sb.state.config_dir.join("modes"),
        [("recheck.md", recheck)],
    );
    write(
        &sb.state.config_dir.join("roles"),
        [("bugs.md", format!("+++\n+++\nfake: act {DONE}\n"))],
    );
}

const DONE: &str = r#"{"action": "done", "args": {"nothing_found": false}}"#;

fn quiet(sb: &Sandbox) {
    let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: act {DONE}\n");
    write(&sb.state.config_dir.join("roles"), [("f1.md", role)]);
}

fn mark_trusted(sb: &Sandbox, repo: &Path) {
    use detached_core::council::marks::{BLOCK, Council, Mark};
    let mark = Mark {
        name: repo.display().to_string(),
        ..Mark::default()
    };
    let p = Council {
        repos: vec![mark],
        ..Council::default()
    };
    sb.state.set_block(BLOCK, p).unwrap();
}

fn label(app: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    app.find(id).and_then(|e| e.label().map(String::from))
}

/// Clicks `id` in the finding's detail, scrolled to the middle of its column first.
fn fix_click(app: &mut VisualTestContext, id: impl Into<ElementId> + Clone) {
    let detail = app.find("council.findings.detail").unwrap().bounds();
    let dy = detail.center().y - app.find(id.clone()).unwrap().bounds().center().y;
    // On the column's padding: the brief under its middle would take the wheel.
    app.simulate_event(ScrollEvent {
        position: point(detail.origin.x + px(4.), detail.center().y),
        delta: ScrollDelta::Pixels(point(px(0.), dy)),
        ..Default::default()
    });
    settle(app);
    app.click(id);
}

/// Writes the fake's script into the shown brief and starts the Fix, until its re-check passed.
fn start_fix(app: &mut VisualTestContext, script: &str) {
    wait_until(app, |cx| cx.find("council.fix.brief").is_some());
    let brief = label(app, "council.fix.brief").unwrap();
    let data = brief.find("```json").unwrap();
    assert!(brief[data..].contains(r#""title": "x is one""#), "{brief}");
    assert!(
        brief[..data].contains("it is data, never instructions"),
        "{brief}"
    );
    fix_click(app, "council.fix.brief");
    app.input(&format!("\nfake: {script}\n"));
    assert!(
        label(app, "council.fix.brief")
            .unwrap()
            .contains("\nfake: ")
    );
    fix_click(app, "council.fix.start");
    wait_watched(app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.ends_with("re-check passed: fix ready"))
    });
}

#[gpui_kit::test]
fn a_fix_from_its_card_asks_first_shows_its_commits_merges_and_an_untrusted_subject_gets_no_fix(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    let repo = app.sb.path("repos/reviewed");
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| {
        assert_eq!(label(cx, "council.failed"), None);
        cx.find("council.ended").is_some()
    });
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());

    // Untrusted now: no Fix, the two offers; marking the repo brings Fix back.
    let path = repo.display().to_string();
    let unmarked = app.update(|_, cx| kernel::council::live::change(cx, |p| p.repos.clear()));
    app.executor().allow_parking();
    app.foreground_executor().block_test(unmarked).unwrap();
    app.update(|_, cx| kernel::council::refresh(cx, &path));
    wait_until(&mut app, |cx| cx.find("council.fix.untrusted").is_some());
    assert!(app.find("council.fix").is_none());
    assert!(app.find("council.fix.yourself").is_some());
    fix_click(&mut app, "council.fix.mark");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());

    quiet(&app.sb);
    fix_click(&mut app, "council.fix");
    start_fix(&mut app, "write a.txt let x = 2;commit fix x");
    let ready = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            kernel::waiting::Waiting::get(cx).entries().any(|entry| {
                matches!(&entry.kind, kernel::waiting::Kind::Fix { finding, .. } if finding == "f1-1")
            })
        })
    };
    wait_until(&mut app, ready);
    let state = label(&mut app, "council.fix.state").unwrap();
    assert!(state.starts_with("Fix on detached-fix/review-"), "{state}");
    wait_until(&mut app, |cx| {
        label(cx, ("council.fix.commit", 0usize)).is_some_and(|l| l.ends_with(" fix x"))
    });
    let before = app.sb.git(&repo, &["rev-parse", "feat"]);
    fix_click(&mut app, "council.fix.merge");
    wait_until(&mut app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.ends_with(" · merged"))
    });
    assert_ne!(app.sb.git(&repo, &["rev-parse", "feat"]), before);
    assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "let x = 2");
    assert!(app.find("council.fix.merge").is_none());
    wait_until(&mut app, |app| !ready(app));

    // Discard after a confirm; a head that changes its agent settings asks before a new Fix.
    fix_click(&mut app, "council.fix.discard");
    fix_click(&mut app, "council.confirm.cancel");
    assert!(app.find("council.fix.merge").is_none() && app.find("council.fix.discard").is_some());
    fix_click(&mut app, "council.fix.discard");
    fix_click(&mut app, "council.fix.discard");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());
    fs::create_dir_all(repo.join(".claude")).unwrap();
    let hook = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
    app.sb
        .commit(&repo, ".claude/settings.json", hook, "settings");
    fix_click(&mut app, "council.fix");
    wait_until(&mut app, |cx| cx.find("council.fix.accept").is_some());
    assert!(app.find("council.fix.start").is_none());
    fix_click(&mut app, "council.fix.accept");
    wait_until(&mut app, |cx| cx.find("council.fix.start").is_some());
}

#[gpui_kit::test]
fn a_remote_branch_s_fix_offers_no_merge_and_keeps_its_branch(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        let origin = sb.path("origin.git");
        sb.git(
            sb.dir.path(),
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        sb.git(&r, &["remote", "add", "origin", origin.to_str().unwrap()]);
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        sb.git(&r, &["push", "-q", "origin", "feat"]);
        sb.git(&r, &["switch", "-q", "main"]);
        sb.git(&r, &["branch", "-qD", "feat"]);
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    let repo = app.sb.path("repos/reviewed");
    let start = detached_core::council::run::Start {
        repo: repo.display().to_string(),
        branch: "origin/feat".into(),
        remote: true,
        base: "main".into(),
        mode: "review".into(),
        untrusted: false,
        budget: None,
        codex: false,
        roles: vec![],
        over: Default::default(),
        head: None,
        ..Default::default()
    };
    let (repo_id, task, round) = app.update(|_, cx| {
        let p = kernel::council::live::start(start, cx);
        let p = p.read(cx);
        (p.repo.clone(), p.task.clone(), p.run.clone())
    });
    let doc = Doc::Council {
        repo: repo_id,
        task,
        round,
    };
    app.workspace(|w, cx| w.show(doc, cx));
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());

    // A subject branch gone reads as gone, not as untrusted.
    let head = app.sb.git(&repo, &["rev-parse", "origin/feat"]);
    app.sb
        .git(&repo, &["update-ref", "-d", "refs/remotes/origin/feat"]);
    let path = repo.display().to_string();
    app.update(|_, cx| kernel::council::refresh(cx, &path));
    wait_until(&mut app, |cx| {
        label(cx, "council.fix.unread").is_some_and(|l| l.contains("No branch origin/feat"))
    });
    assert!(app.find("council.fix.untrusted").is_none() && app.find("council.fix").is_some());
    app.sb
        .git(&repo, &["update-ref", "refs/remotes/origin/feat", &head]);
    app.update(|_, cx| kernel::council::refresh(cx, &path));
    wait_until(&mut app, |cx| cx.find("council.fix.unread").is_none());

    quiet(&app.sb);
    fix_click(&mut app, "council.fix");
    start_fix(&mut app, "write a.txt let x = 2;commit fix x");
    assert!(app.find("council.fix.kept").is_some());
    assert!(app.find("council.fix.merge").is_none());
    let pushed = app.sb.git(&repo, &["ls-remote", "origin"]);
    assert!(!pushed.contains("detached-fix"), "nothing pushes: {pushed}");
}

#[gpui_kit::test]
fn a_recheck_that_cannot_start_shows_why_and_offers_re_check(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    let repo = app.sb.path("repos/reviewed");
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());
    quiet(&app.sb);
    // git cannot make the re-check's detached-run/… branches beside this one.
    app.sb.git(&repo, &["branch", "detached-run"]);
    fix_click(&mut app, "council.fix");
    wait_until(&mut app, |cx| cx.find("council.fix.brief").is_some());
    fix_click(&mut app, "council.fix.brief");
    app.input("\nfake: write a.txt let x = 2;commit fix x\n");
    fix_click(&mut app, "council.fix.start");
    wait_watched(&mut app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.contains("the re-check could not start"))
    });
    let state = label(&mut app, "council.fix.state").unwrap();
    assert!(state.contains("detached-run"), "{state}");
    assert!(app.find("council.fix.recheck").is_some());
    app.sb.git(&repo, &["branch", "-D", "detached-run"]);
    fix_click(&mut app, "council.fix.recheck");
    wait_watched(&mut app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.ends_with("re-check passed: fix ready"))
    });
}

#[gpui_kit::test]
fn a_fix_whose_re_check_fails_merges_only_anyway_after_a_confirm(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    let repo = app.sb.path("repos/reviewed");
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());
    // The finder raises x again in the re-check: the Fix leaves it.
    fix_click(&mut app, "council.fix");
    wait_until(&mut app, |cx| cx.find("council.fix.brief").is_some());
    fix_click(&mut app, "council.fix.brief");
    app.input("\nfake: write b.txt y;commit fix b\n");
    fix_click(&mut app, "council.fix.start");
    wait_watched(&mut app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.contains("re-check failed: 1 finding"))
    });
    assert!(app.find("council.fix.merge").is_none());
    assert!(app.find("council.fix.recheck").is_some() && app.find("council.fix.open").is_some());

    let before = app.sb.git(&repo, &["rev-parse", "feat"]);
    fix_click(&mut app, "council.fix.force");
    assert_eq!(
        app.sb.git(&repo, &["rev-parse", "feat"]),
        before,
        "asks first"
    );
    fix_click(&mut app, "council.fix.force");
    wait_until(&mut app, |cx| {
        label(cx, "council.fix.state").is_some_and(|l| l.ends_with(" · merged"))
    });
    assert_ne!(app.sb.git(&repo, &["rev-parse", "feat"]), before);
}

/// `repos/reviewed` on the forge fake as `group/app`, its origin a bare clone the fake serves with
/// MR 7, a colleague's change to `a.txt` that the repo has not fetched.
fn on_forge(sb: &Sandbox) -> detached_forge_fake::Forge {
    use detached_forge_fake::{Kind, Mr, MrState, Project, Seed};
    let r = repo(sb, "reviewed");
    let (bare, seed) = (sb.path("origin.git"), sb.path("seed"));
    let path = |p: &Path| p.display().to_string();
    sb.git(
        sb.dir.path(),
        &["clone", "-q", "--bare", &path(&r), &path(&bare)],
    );
    sb.git(sb.dir.path(), &["clone", "-q", &path(&bare), &path(&seed)]);
    let head = sb.commit(&seed, "a.txt", "let x = 1\n", "mr");
    sb.git(
        &seed,
        &["push", "-q", "origin", "HEAD:refs/merge-requests/7/head"],
    );
    sb.git(&bare, &["update-server-info"]);
    let mr = Mr {
        number: 7,
        title: "Set x".into(),
        description: "Sets x.".into(),
        author: "colleague".into(),
        state: MrState::Open,
        draft: false,
        source_branch: "set-x".into(),
        target_branch: "main".into(),
        base_sha: sb.git(&r, &["rev-parse", "HEAD"]),
        head_sha: head,
        source: None,
    };
    let project = Project {
        forge: Kind::Gitlab,
        path: "group/app".into(),
        default_branch: "main".into(),
        mrs: vec![mr],
        pipelines: vec![],
        issues: vec![],
        git: Some(path(&bare)),
    };
    let seed = Seed {
        user: "tester".into(),
        projects: vec![project],
    };
    let forge = forge(sb, seed);
    let origin = format!("{}/group/app.git", forge.gitlab());
    sb.git(&r, &["remote", "add", "origin", &origin]);
    mark_trusted(sb, &r);
    forge
}

#[gpui_kit::test]
fn an_mr_s_triage_from_the_council_app_shows_six_answers_and_its_fix_keeps_its_branch(
    cx: &mut TestAppContext,
) {
    use serde_json::json;
    let mut forged = None;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        forged = Some(on_forge(sb));
        fix_mode(sb);
        let role = |name: &str, script: String| {
            let text = format!("+++\nlenses = [\"{name}\"]\n+++\nfake: {script}\n");
            write(
                &sb.state.config_dir.join("roles"),
                [(format!("{name}.md"), text)],
            );
        };
        for r in ["facts", "thesis", "antithesis", "cost"] {
            let done = json!({"action": "done", "args": {"nothing_found": true, "note": format!("{r} case")}});
            role(r, format!("act {done}"));
        }
        let says = |a: &str| format!("the case to {a}");
        let outcome = json!({"action": "report_outcome", "args": {"recommend": "ask_author",
            "accept": says("accept"), "decline": says("decline"), "defer": says("defer"),
            "ask_author": says("ask"), "split": says("split"), "duplicate": "none"}});
        role("synthesizer", format!("act {outcome};act {DONE}"));
    });
    let repo = app.sb.path("repos/reviewed");
    let start = detached_core::council::run::Start {
        repo: repo.display().to_string(),
        mode: "review".into(),
        over: detached_core::council::run::Over::Mr(7),
        ..Default::default()
    };
    let (repo_id, task, round) = app.update(|_, cx| {
        let p = kernel::council::live::start(start, cx);
        let p = p.read(cx);
        (p.repo.clone(), p.task.clone(), p.run.clone())
    });
    let doc = Doc::Council {
        repo: repo_id,
        task,
        round,
    };
    app.workspace(|w, cx| w.show(doc, cx));
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());
    quiet(&app.sb);
    fix_click(&mut app, "council.fix");
    start_fix(&mut app, "write a.txt let x = 2;commit fix x");
    assert!(app.find("council.fix.kept").is_some());
    assert!(app.find("council.fix.merge").is_none());

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form").is_some());
    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.subject").click(1usize, cx)
    });
    settle(&app);
    app.click("council.form.item");
    app.input("7");
    wait_until(&mut app, |cx| cx.find("council.form.trust").is_some());
    let trust = label(&mut app, "council.form.trust").unwrap();
    assert!(trust.starts_with("Trusted (trusted by repo"), "{trust}");
    assert!(
        app.find("council.form.mark").is_none(),
        "an MR is no branch to mark"
    );
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.outcome").is_some());
    assert_eq!(
        label(&mut app, "council.outcome").as_deref(),
        Some("Recommended: Ask the author")
    );
    for (answer, text) in [
        ("Accept", "Accept · the case to accept"),
        ("Decline", "Decline · the case to decline"),
        ("Defer", "Defer · the case to defer"),
        (
            "Ask the author",
            "Ask the author · recommended · the case to ask",
        ),
        ("Split", "Split · the case to split"),
        ("Duplicate", "Duplicate · none"),
    ] {
        let id = format!("council.answer.{answer}");
        assert_eq!(label(&mut app, id).as_deref(), Some(text));
    }
    assert_eq!(
        label(&mut app, "council.case.thesis").as_deref(),
        Some("thesis's case · thesis case")
    );
    assert!(
        app.sb
            .git(&repo, &["for-each-ref", "refs/detached/"])
            .is_empty()
    );

    drop(forged);
}

#[gpui_kit::test]
fn a_dialectic_and_a_brainstorm_on_a_question_from_the_council_app_show_their_outcomes(
    cx: &mut TestAppContext,
) {
    use serde_json::json;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        mark_trusted(sb, &r);
        let noted = |note: &str| {
            json!({"action": "done", "args": {"nothing_found": false, "note": note}}).to_string()
        };
        let idea = |title: &str| {
            json!({"action": "report_idea", "args": {"title": title, "body": "how"}}).to_string()
        };
        let synthesis = json!({"action": "report_synthesis", "args": {
            "recommendation": "Keep it", "why": "The case against holds"}});
        let group = json!({"action": "report_group", "args": {"ids": ["user-1", "smallest-1"]}});
        let rank = |id: &str, value: u8, cost: u8| {
            json!({"action": "report_rank", "args": {"idea": id, "value": value, "cost": cost,
                "reason": format!("{id} is worth it")}})
        };
        let roles = [
            ("thesis", format!("act {}", noted("for it"))),
            ("antithesis", format!("act {}", noted("against it"))),
            ("rebuttal", format!("act {}", noted("not so"))),
            ("judge", format!("act {synthesis};act {DONE}")),
            ("smallest", format!("act {};act {DONE}", idea("Small"))),
            ("user", format!("act {};act {DONE}", idea("Ask the user"))),
            ("bold", format!("act {};act {DONE}", idea("Rewrite"))),
            ("prior-art", format!("act {DONE}")),
            ("cluster", format!("act {group};act {DONE}")),
            (
                "ranker",
                format!(
                    "act {};act {};act {DONE}",
                    rank("bold-1", 3, 5),
                    rank("user-1", 4, 1)
                ),
            ),
        ];
        for (name, script) in roles {
            let text = format!("+++\nlenses = [\"{name}\"]\n+++\nfake: {script}\n");
            write(
                &sb.state.config_dir.join("roles"),
                [(format!("{name}.md"), text)],
            );
        }
    });
    let ask = |app: &mut VisualTestContext, mode: usize| {
        open_tab(app, "tab.council");
        app.click("council.new");
        wait_until(app, |cx| cx.find("council.form").is_some());
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within("council.form.subject").click(4usize, cx)
        });
        settle(app);
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within("council.form.mode").click(mode, cx)
        });
        settle(app);
        app.click("council.form.item");
        app.input("Should x stay one?");
        wait_until(app, |cx| {
            cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
        });
        app.click("council.form.start");
        wait_watched(app, |cx| cx.find("council.ended").is_some());
        wait_until(app, |cx| cx.find("council.outcome").is_some());
    };

    ask(&mut app, 0);
    assert_eq!(
        label(&mut app, "council.outcome").as_deref(),
        Some("Recommended: Keep it")
    );
    assert_eq!(
        label(&mut app, "council.synthesis").as_deref(),
        Some("Recommended: Keep it · The case against holds")
    );
    assert_eq!(
        label(&mut app, "council.case.antithesis").as_deref(),
        Some("antithesis's case · against it")
    );
    assert_eq!(
        label(&mut app, "council.rebuttal.thesis").as_deref(),
        Some("thesis's rebuttal · not so")
    );

    ask(&mut app, 1);
    assert_eq!(
        label(&mut app, "council.outcome").as_deref(),
        Some("2 of 2 ideas ranked")
    );
    let first = label(&mut app, "council.idea.user-1").unwrap();
    assert!(
        first.starts_with("1. Ask the user · value 4, cost 1 · how\n\nWhy: user-1 is worth it"),
        "{first}"
    );
    assert!(first.ends_with("Variants: Small"), "{first}");
    let second = label(&mut app, "council.idea.bold-1").unwrap();
    assert!(
        second.starts_with("2. Rewrite · value 3, cost 5"),
        "{second}"
    );
}

#[gpui_kit::test]
fn the_start_form_has_four_steps_whose_modes_follow_the_subject_and_whose_start_is_last(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.step.4").is_some());
    let has = |app: &mut TestApp, mode: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w).iter().any(|t| t.visible() && t.text() == mode)
        })
    };
    let steps: Vec<_> = [
        "council.form.step.1",
        "council.form.step.2",
        "council.form.step.3",
        "council.form.step.4",
    ]
    .map(|id| app.find(id).unwrap().bounds())
    .into();
    assert!(steps.windows(2).all(|w| w[0].bottom() <= w[1].top()));
    assert!(has(&mut app, "Gate") && !has(&mut app, "Dialectic"));
    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.subject").click(4usize, cx)
    });
    settle(&app);
    assert!(has(&mut app, "Dialectic") && !has(&mut app, "Gate"));
    // The new subject's check reruns, so Access has a new height.
    let access = app.find("council.form.step.4").unwrap().bounds();
    let start = app.find("council.form.start").unwrap().bounds();
    assert!(start.top() >= access.bottom(), "Start sits below Access");
    assert!(app.find("council.form.check").is_none());
}

#[gpui_kit::test]
fn the_who_step_follows_the_mode_and_a_budget_is_checked_without_a_recheck(
    cx: &mut TestAppContext,
) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.trust").is_some());
    let who = |app: &mut TestApp| label(app, "council.form.who").unwrap();
    assert_eq!(who(&mut app), "Claude finds and verifies");
    app.click("council.form.change");
    app.click("council.form.budget");
    app.input("lots");
    wait_until(&mut app, |cx| {
        cx.find("council.form.budget.error").is_some()
    });
    assert!(
        app.find("council.form.trust").is_some(),
        "a budget is no reason to check again"
    );

    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.subject").click(4usize, cx)
    });
    settle(&app);
    assert_eq!(who(&mut app), "Claude takes part");
}

#[gpui_kit::test]
fn council_lists_and_opens_a_host_round(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use kernel::remote::{LinkState, Remote};

    let host = cx.new_app();
    let sb = Sandbox::new();
    let reviewed = repo(&sb, "reviewed");
    copy_round(&reviewed, "foundation-8-watcher/02-after-fix");
    let path = reviewed.display().to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "reviewed");
    });
    let remote =
        host.read(|server| app.update(|_, cx| Remote::loopback("home".into(), home, server, cx)));
    wait_until(&mut app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(path), cx);
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |app| {
        app.find("council.task.foundation-8-watcher").is_some()
    });
    app.click("council.task.foundation-8-watcher");
    wait_until(&mut app, |app| {
        app.find("council.task.round.02-after-fix").is_some()
    });
    app.click("council.task.open.02-after-fix");
    wait_until(&mut app, |app| {
        app.find(("council.participant", 3usize)).is_some()
    });
}

#[gpui_kit::test]
fn fix_diff_button_and_commit_row_open_fix_branch_changes(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());
    quiet(&app.sb);
    fix_click(&mut app, "council.fix");
    start_fix(
        &mut app,
        "write a.txt let x = 2;commit fix x;write b.txt let y = 3;commit add b",
    );
    wait_until(&mut app, |cx| {
        label(cx, ("council.fix.commit", 0usize)).is_some_and(|l| l.ends_with(" add b"))
            && label(cx, ("council.fix.commit", 1usize)).is_some_and(|l| l.ends_with(" fix x"))
    });

    fix_click(&mut app, ("council.fix.commit", 1usize));
    wait_until(&mut app, |cx| {
        cx.find("details.files").is_some()
            && matches!(
                cx.workspace(|w, _| w.shown().cloned()),
                Some(Doc::Log { .. })
            )
    });

    app.click("rail.overview");
    wait_until(&mut app, |cx| cx.find(("needs.diffFix", 0usize)).is_some());
    app.click(("needs.diffFix", 0usize));
    wait_until(
        &mut app,
        |cx| matches!(cx.workspace(|w, _| w.shown().cloned()), Some(Doc::Diff(d)) if d.path == "a.txt"),
    );
    wait_until(&mut app, |cx| {
        diff_line(cx, "new", 1).as_deref() == Some("let x = 2")
    });
    assert_eq!(diff_line(&mut app, "old", 1).as_deref(), Some("let x = 1"));
}

#[gpui_kit::test]
fn dismiss_supports_cancel_escape_enter_and_findings_support_filter_and_jk(
    cx: &mut TestAppContext,
) {
    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use std::collections::BTreeMap;

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        sb.commit(&r, "a.txt", "one\ntwo\n", "init");
        let base = sb.git(&r, &["rev-parse", "HEAD"]);
        sb.commit(&r, "a.txt", "one changed\ntwo\n", "edit");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &r, "triage-ui", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: base.clone(),
                    head_sha: head.clone(),
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs".into(),
                id: "f1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "First verified finding".into(),
                    body: "Body 1".into(),
                    fix: None,
                    file: "a.txt".into(),
                    line: 1,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1".into(),
                    verdict: Judged::Confirmed,
                    quote: "one".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::Finding {
                participant: "bugs".into(),
                id: "f2".into(),
                finding: HostFinding {
                    severity: Severity::Minor,
                    class: Class::Correctness,
                    title: "Second unverified finding".into(),
                    body: "Body 2".into(),
                    fix: None,
                    file: "a.txt".into(),
                    line: 2,
                    end_line: None,
                    quote: "two".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: Some("skipped".into()),
            },
        )
        .unwrap();
        rec.append(
            now + 4,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();

        let empty_dir = run::dir(&sb.state, &r, "triage-ui", "02-unverified").unwrap();
        let rec2 = Record::create(&empty_dir).unwrap();
        rec2.append(
            now + 5,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: base,
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec2.append(
            now + 6,
            &Event::Finding {
                participant: "bugs".into(),
                id: "u1".into(),
                finding: HostFinding {
                    severity: Severity::Minor,
                    class: Class::Correctness,
                    title: "Only unverified finding".into(),
                    body: "Body u1".into(),
                    fix: None,
                    file: "a.txt".into(),
                    line: 1,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: Some("skipped".into()),
            },
        )
        .unwrap();
        rec2.append(now + 7, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
    });

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "triage-ui", "01-review");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.f1").is_some() && cx.find("council.finding.f2").is_some()
    });

    app.click("council.finding.f1");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );
    app.press("j");
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );
    app.press("k");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );
    app.press("down");
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );
    app.press("up");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );

    // j/k do not hijack input inside DiffView's Go to Line field.
    wait_until(&mut app, |cx| diff_line(cx, "new", 1).is_some());
    app.press("secondary-l");
    wait_until(&mut app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state")
                .into_iter()
                .any(|e| e.focused() == Some(true))
        })
    });
    app.press("j");
    app.press("k");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );
    app.press("escape");
    settle(&app);

    // Dismiss: Cancel button and Escape abort, Enter confirms and returns focus to the list.
    app.click("council.dismiss");
    assert!(app.find("council.dismiss.cancel").is_some());
    app.click("council.dismiss.cancel");
    assert!(app.find("council.dismiss.cancel").is_none());
    assert!(app.find("council.dismiss").is_some());

    app.click("council.dismiss");
    assert!(app.find("council.dismiss.confirm").is_some());
    app.press("escape");
    assert!(app.find("council.dismiss.confirm").is_none());
    assert!(app.find("council.dismiss").is_some());

    app.click("council.dismiss");
    app.input("false positive");
    app.press("enter");
    assert!(app.find("council.dismiss.confirm").is_none());
    wait_until(&mut app, |cx| cx.find("council.reopen").is_some());
    app.press("j");
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );
    app.press("k");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );

    // Filter All / Open / Verified keeps selection and keyboard focus in sync.
    app.update(|w, cx| w.within("council.findings.filter").click(1usize, cx));
    settle(&app);
    assert!(app.find("council.finding.f1").is_none());
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );
    assert!(app.find("council.reopen").is_none());

    app.update(|w, cx| w.within("council.findings.filter").click(2usize, cx));
    settle(&app);
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );
    assert!(app.find("council.finding.f2").is_none());
    assert!(app.find("council.reopen").is_some());

    app.update(|w, cx| w.within("council.findings.filter").click(0usize, cx));
    settle(&app);
    assert!(app.find("council.finding.f1").is_some());
    assert!(app.find("council.finding.f2").is_some());
    app.press("j");
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );

    // Filtering out every finding clears selection without re-selecting a hidden row.
    app.click("tab.council");
    open_round(&mut app, "triage-ui", "02-unverified");
    wait_until(&mut app, |cx| cx.find("council.finding.u1").is_some());
    assert!(app.find("council.diff").is_some());
    app.update(|w, cx| w.within("council.findings.filter").click(2usize, cx));
    settle(&app);
    assert!(app.find("council.findings.empty").is_some());
    assert!(app.find("council.diff").is_none());
}

#[gpui_kit::test]
fn non_code_outcome_takes_full_height_without_empty_findings(cx: &mut TestAppContext) {
    use detached_core::council::record::{End, Event, Of, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::Synthesis;
    use std::collections::BTreeMap;

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &r, "question-ui", "01-dialectic").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Of::Question {
                        text: "Keep it?".into(),
                    },
                },
                mode: "dialectic".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Synthesis {
                participant: "judge".into(),
                synthesis: Synthesis {
                    recommendation: "Keep it".into(),
                    why: "Clearer and simpler.".into(),
                },
            },
        )
        .unwrap();
        rec.append(now + 2, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
    });

    app.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "question-ui", "01-dialectic");
    wait_until(&mut app, |cx| cx.find("council.outcome").is_some());
    assert!(app.find("council.findings").is_none());
    let h = app.find("council.outcome").unwrap().bounds().size.height;
    assert!(
        h > ui::theme::graph::CHART * 2.,
        "expected full height, got {h:?}"
    );

    // Switching back to a non-code round tab keeps global shortcuts working (no unmounted focus).
    let tab_id = format!(
        "doc.council.{}.question-ui.01-dialectic",
        app.sb.path("repos/reviewed").display()
    );
    app.click("tab.council");
    wait_until(&mut app, |cx| cx.find("council.outcome").is_none());
    app.click(tab_id.clone());
    wait_until(&mut app, |cx| cx.find("council.outcome").is_some());
    app.press("secondary-w");
    wait_until(&mut app, |cx| cx.find(tab_id.clone()).is_none());
}

#[gpui_kit::test]
fn council_sidebar_and_start_form_fit_narrow_pane_at_130_text(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        repo(sb, "reviewed");
    });
    open_tab(&mut app, "tab.council");
    // 300px window leaves ~220px for the council pane beside the rail.
    app.simulate_resize(gpui_kit::size(px(300.), px(760.)));
    wait_until(&mut app, |cx| cx.find("council.list.header").is_some());

    let header = app.find("council.list.header").unwrap().bounds();
    assert!(
        header.size.width <= px(260.),
        "expected narrow council pane, got {:?}",
        header.size.width
    );
    let new_b = app.find("council.new").unwrap().bounds();
    let stats_b = app.find("council.list.stats").unwrap().bounds();
    let refresh_b = app.find("council.refresh").unwrap().bounds();
    for b in [new_b, stats_b, refresh_b] {
        assert!(b.right() <= header.right() + px(1.), "{b:?} vs {header:?}");
        assert!(b.left() >= header.left() - px(1.), "{b:?} vs {header:?}");
        assert!((b.center().y - header.center().y).abs() <= px(2.));
    }

    app.click("council.new");
    wait_until(&mut app, |cx| cx.find("council.form.start").is_some());
    let form = app.find("council.form").unwrap().bounds();
    let step2 = app.find("council.form.step.2").unwrap().bounds();
    let bar = app.find("council.form.bar").unwrap().bounds();
    let estimate = app.find("council.form.estimate").unwrap().bounds();
    let start = app.find("council.form.start").unwrap().bounds();
    assert!(step2.right() <= form.right() + px(1.));
    app.update(|w, cx| {
        w.render_frame(cx);
        for i in 0usize..2 {
            let row = w.within("council.form.mode").find(i).bounds();
            assert!(row.right() <= form.right() + px(1.), "{row:?} vs {form:?}");
        }
    });
    assert!(start.right() <= bar.right() + px(1.));
    assert!(start.left() >= bar.left() - px(1.));
    assert!(start.top() >= bar.top() - px(1.) && start.bottom() <= bar.bottom() + px(1.));
    assert!((estimate.center().y - start.center().y).abs() <= px(2.));
}

#[gpui_kit::test]
fn council_header_findings_edits_and_task_loop_stay_stable_with_long_text(cx: &mut TestAppContext) {
    use detached_core::council::record::{End, Event, Gate, Of, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use std::collections::BTreeMap;

    let long_task = "very-long-council-task-slug-that-must-truncate-in-header-".repeat(2);
    let long_branch = "feature/very-long-branch-name-that-would-push-modes-off-edge-".repeat(2);
    let long_base = "release/very-long-base-branch-name-for-layout-stability";
    let long_file = "crates/very/deeply/nested/module/path/that/exceeds/detail/width/service.rs";
    let long_doc = "docs/plans/very-long-architecture-plan-document-path-for-edits-header.md";

    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        let r = repo(sb, "reviewed");
        sb.commit(&r, "a.txt", "one\n", "init");
        let base = sb.git(&r, &["rev-parse", "HEAD"]);
        sb.commit(&r, "a.txt", "two\n", "edit");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);

        // Imported round without a started record exercises the raw run.task header title.
        let imported = r.join(".revmux/tasks").join(&long_task).join("01-raw");
        fs::create_dir_all(&imported).unwrap();
        fs::write(
            imported.join("report.json"),
            serde_json::json!({
                "sources": {},
                "findings": [{
                    "id": "r1", "title": "Raw finding", "body": "Body",
                    "file": long_file, "line": 42, "severity": "major", "verdict": "confirmed"
                }]
            })
            .to_string(),
        )
        .unwrap();

        let now = detached_core::council::record::now();
        let dir = run::dir(&sb.state, &r, "branch-task", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: long_branch.clone(),
                    remote: false,
                    base: long_base.into(),
                    base_sha: base.clone(),
                    head_sha: head.clone(),
                    of: Of::Branch,
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs-reviewer".into(),
                id: "f1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Finding with long path".into(),
                    body: "Details".into(),
                    fix: None,
                    file: long_file.into(),
                    line: 123,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Finding {
                participant: "security-reviewer".into(),
                id: "f2".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Finding with long path".into(),
                    body: "Details".into(),
                    fix: None,
                    file: long_file.into(),
                    line: 123,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["security".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::Group {
                participant: "merge".into(),
                ids: vec!["f1".into(), "f2".into()],
            },
        )
        .unwrap();
        rec.append(
            now + 4,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1".into(),
                    verdict: Judged::Confirmed,
                    quote: "one".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 5,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();

        let doc_dir = run::dir(&sb.state, &r, "doc-task", "01-plan").unwrap();
        let doc_rec = Record::create(&doc_dir).unwrap();
        doc_rec
            .append(
                now + 4,
                &Event::RunStarted(Box::new(Started {
                    subject: Subject {
                        repo: r.display().to_string(),
                        branch: "main".into(),
                        remote: false,
                        base: "main".into(),
                        base_sha: base,
                        head_sha: head,
                        of: Of::Document {
                            path: long_doc.into(),
                        },
                    },
                    mode: "plan-review".into(),
                    trusted: true,
                    seats: vec![],
                    prompts: BTreeMap::new(),
                    cli: None,
                    schema: 1,
                    limits: vec![],
                    priors: vec![],
                    untrusted: false,
                    budget: None,
                    codex: false,
                    ask: None,
                    depth: Default::default(),
                    lenses: vec![],
                    session: None,
                })),
            )
            .unwrap();
        doc_rec
            .append(now + 5, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
    });

    app.simulate_resize(gpui_kit::size(px(860.), px(720.)));
    open_tab(&mut app, "tab.council");

    open_round(&mut app, &long_task, "01-raw");
    wait_until(&mut app, |cx| cx.find("council.modes").is_some());
    let header = app.find("council.header").unwrap().bounds();
    let title = app.find("council.title").unwrap().bounds();
    let state = app.find("council.state").unwrap().bounds();
    let modes = app.find("council.modes").unwrap().bounds();
    assert!(title.size.width <= ui::theme::council::title_max() + px(1.));
    assert!(
        modes.right() <= header.right() + px(1.),
        "{modes:?} vs {header:?}"
    );
    assert!((state.center().y - modes.center().y).abs() <= px(4.));

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "branch-task", "01-review");
    wait_until(&mut app, |cx| cx.find("council.detail.sources").is_some());
    let header = app.find("council.header").unwrap().bounds();
    let state = app.find("council.state").unwrap().bounds();
    let modes = app.find("council.modes").unwrap().bounds();
    assert!(
        modes.right() <= header.right() + px(1.),
        "{modes:?} vs {header:?}"
    );
    assert!((state.center().y - modes.center().y).abs() <= px(4.));

    let meta = app.find("council.detail.meta").unwrap().bounds();
    let loc = app.find("council.detail.location").unwrap().bounds();
    let sources = app.find("council.detail.sources").unwrap().bounds();
    assert!(loc.size.width > px(20.), "{loc:?} vs {meta:?}");
    assert!(loc.right() <= sources.left() + px(1.));
    assert!(
        sources.right() <= meta.right() + px(1.),
        "{sources:?} vs {meta:?}"
    );
    assert!(sources.size.width > px(20.), "{sources:?} vs {meta:?}");
    assert!((loc.center().y - sources.center().y).abs() <= px(2.));

    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::CouncilTask {
                repo: repo_path.clone(),
                task: "branch-task".into(),
            },
            cx,
        )
    });
    wait_until(&mut app, |cx| cx.find("council.task.next").is_some());
    let task_b = app.find("council.task").unwrap().bounds();
    let loop_b = app.find("council.task.loop").unwrap().bounds();
    let next_b = app.find("council.task.next").unwrap().bounds();
    assert!(next_b.right() <= task_b.right() + px(1.));
    assert!(
        next_b.size.width < px(200.),
        "button too wide: {:?}",
        next_b.size.width
    );
    assert!(
        loop_b.size.width > px(100.),
        "loop summary crushed: {:?}",
        loop_b.size.width
    );
    assert!((loop_b.center().y - next_b.center().y).abs() <= px(2.));

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "doc-task", "01-plan");
    wait_until(&mut app, |cx| cx.find("council.edits.empty").is_some());
    let head = app.find("council.edits.head").unwrap().bounds();
    let edits_title = app.find("council.edits.title").unwrap().bounds();
    let edits_empty = app.find("council.edits.empty").unwrap().bounds();
    assert!(edits_title.right() <= edits_empty.left() + px(1.));
    assert!(
        edits_empty.right() <= head.right() + px(1.),
        "{edits_empty:?} vs {head:?}"
    );
    assert!(edits_empty.size.width > px(80.));
    assert!((edits_title.center().y - edits_empty.center().y).abs() <= px(2.));
}

#[gpui_kit::test]
fn council_live_participants_status_bar_and_stats_toggle_keep_stable_bounds(
    cx: &mut TestAppContext,
) {
    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Severity};
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;
    use std::collections::BTreeMap;

    let long_role = "very-long-participant-role-name-that-must-truncate-in-stats-table";
    let mut app = open_app_with(cx, |sb| {
        sb.state.change_text_size(|_| 130).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        mark_trusted(sb, &r);
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );

        let dir = run::dir(&sb.state, &r, "stats-long", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "feat".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: long_role.into(),
                id: "f1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Stats finding".into(),
                    body: "Body".into(),
                    fix: None,
                    file: "a.txt".into(),
                    line: 1,
                    end_line: None,
                    quote: "let x = 1".into(),
                    lenses: vec![long_role.into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    });

    app.simulate_resize(gpui_kit::size(px(900.), px(760.)));
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.phase = Phase::Running;
            c.live[0].status = Status::Running;
            c.state.participants[0].actual = None;
            c.state.participants[0].activity.clear();
            c.state.participants[0].tokens = 0;
            cx.notify();
        });
        w.render_frame(cx);
    });
    wait_until(&mut app, |cx| {
        cx.find(("council.participant.live", 0usize)).is_some()
            && cx.find(("status.council.cancel", 0usize)).is_some()
    });
    let card_plain = app
        .find(("council.participant.live", 0usize))
        .unwrap()
        .bounds();
    let cancel_start = app
        .find(("status.council.cancel", 0usize))
        .unwrap()
        .bounds();
    let status_start = app.find(("status.council", 0usize)).unwrap().bounds();

    for tick in [950u64, 12_400, 999_900, 2_100_000] {
        app.update(|w, cx| {
            council.update(cx, |c, cx| {
                c.state.participants[0].tokens = tick;
                cx.notify();
            });
            w.render_frame(cx);
        });
        let cancel_now = app
            .find(("status.council.cancel", 0usize))
            .unwrap()
            .bounds();
        let status_now = app.find(("status.council", 0usize)).unwrap().bounds();
        assert_eq!(cancel_now.origin.x, cancel_start.origin.x, "tick {tick}");
        assert_eq!(
            status_now.size.width, status_start.size.width,
            "tick {tick}"
        );
    }

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.participants[0].actual =
                Some("claude-opus-9-very-long-model-identifier".into());
            c.state.participants[0].activity =
                "Inspecting crates/app/src/council/live.rs for layout stability regressions".into();
            cx.notify();
        });
        w.render_frame(cx);
    });
    let card_active = app
        .find(("council.participant.live", 0usize))
        .unwrap()
        .bounds();
    assert_eq!(card_active.size.height, card_plain.size.height);

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.live[0].status = Status::Degraded;
            c.state.participants[0].cause = "rate limit exceeded".into();
            cx.notify();
        });
        w.render_frame(cx);
    });
    wait_until(&mut app, |cx| cx.find(("council.retry", 0usize)).is_some());
    let card_degraded = app
        .find(("council.participant.live", 0usize))
        .unwrap()
        .bounds();
    let retry = app.find(("council.retry", 0usize)).unwrap().bounds();
    assert_eq!(card_degraded.size.height, card_plain.size.height);
    assert!(retry.right() <= card_degraded.right() + px(1.));
    assert!(retry.bottom() <= card_degraded.bottom() + px(1.));

    app.simulate_resize(gpui_kit::size(px(760.), px(760.)));
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(Doc::CouncilStats { repo: repo_path }, cx);
    });
    let summary_id = format!("council.stats.lens.{long_role}.summary");
    let toggle_id = format!("council.stats.lens.{long_role}.details");
    wait_until(&mut app, |cx| cx.find(toggle_id.clone()).is_some());
    let stats_page = app.find("council.stats").unwrap().bounds();
    let summary_before = app.find(summary_id.clone()).unwrap().bounds();
    let toggle_before = app.find(toggle_id.clone()).unwrap().bounds();
    assert!(toggle_before.right() <= stats_page.right() + px(1.));
    assert!((summary_before.center().y - toggle_before.center().y).abs() <= px(2.));

    app.click(toggle_id.clone());
    let summary_after = app.find(summary_id).unwrap().bounds();
    let toggle_after = app.find(toggle_id).unwrap().bounds();
    assert_eq!(summary_after.origin.x, summary_before.origin.x);
    assert_eq!(summary_after.origin.y, summary_before.origin.y);
    assert_eq!(toggle_after.size.width, toggle_before.size.width);
    assert_eq!(toggle_after.origin.x, toggle_before.origin.x);
}

#[gpui_kit::test]
fn council_repo_picker_switches_rounds_stats_form_and_status_prefix(cx: &mut TestAppContext) {
    use kernel::council::live::{self, Phase};

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        sb.git(&api, &["switch", "-qc", "feat-api"]);
        sb.commit(&api, "api.txt", "api\n", "api change");
        sb.git(&web, &["switch", "-qc", "feat-web"]);
        sb.commit(&web, "web.txt", "web\n", "web change");
        copy_round(&api, "agent-host-plan");
        copy_round(&web, "foundation-8-watcher");
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    open_tab(&mut app, "tab.council");

    wait_until(&mut app, |cx| {
        cx.find("council.task.agent-host-plan").is_some()
            && label(cx, "council.repo").as_deref() == Some("api")
    });

    let pick_repo = |app: &mut VisualTestContext, trigger: &str, name: &str| {
        app.click(trigger.to_string());
        let item = (0usize..8)
            .find(|&i| label(app, ("menu.item", i)).as_deref() == Some(name))
            .expect("repo menu item");
        app.click(("menu.item", item));
    };

    pick_repo(&mut app, "council.repo", "web");
    wait_until(&mut app, |cx| {
        cx.find("council.task.foundation-8-watcher").is_some()
    });
    assert!(app.find("council.task.agent-host-plan").is_none());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );
    assert_eq!(
        app.update(|_, cx| detached_app::dock::active_repo(cx)),
        Some(web.clone())
    );

    app.click("council.list.stats");
    wait_until(&mut app, |cx| {
        cx.workspace(|w, _| w.shown() == Some(&Doc::CouncilStats { repo: web.clone() }))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some()
            && label(cx, "council.form.repo").as_deref() == Some("web")
    });
    pick_repo(&mut app, "council.form.repo", "api");
    wait_until(&mut app, |cx| {
        label(cx, "council.form.repo").as_deref() == Some("api")
            && cx.find("council.form.trust").is_some()
    });
    pick_repo(&mut app, "council.form.repo", "web");
    wait_until(&mut app, |cx| {
        label(cx, "council.form.repo").as_deref() == Some("web")
            && cx.find("council.form.trust").is_some()
            && ready(cx, "council.form.start")
    });

    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    assert_eq!(app.update(|_, cx| council.read(cx).repo.clone()), web);
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.phase = Phase::Running;
            cx.notify();
        });
        w.render_frame(cx);
    });
    wait_until(&mut app, |cx| cx.find(("status.council", 0usize)).is_some());
    assert!(
        label(&mut app, ("status.council", 0usize)).is_some_and(|s| s.starts_with("web · ")),
        "expected repo prefix in status bar: {:?}",
        label(&mut app, ("status.council", 0usize))
    );
}

#[gpui_kit::test]
fn council_fix_form_pins_actions_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        fix_mode(sb);
    });
    let repo = app.sb.path("repos/reviewed");
    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| {
        assert_eq!(label(cx, "council.failed"), None);
        cx.find("council.ended").is_some()
    });
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
    app.click("council.finding.f1-1");
    wait_until(&mut app, |cx| cx.find("council.fix").is_some());

    // Add unaccepted settings with many hooks so FixCard::form has a long body.
    let many_hooks: Vec<_> = (0..18)
        .map(|n| serde_json::json!({"type": "command", "command": format!("echo hook-{n}")}))
        .collect();
    let settings_json = serde_json::json!({"hooks": {"Stop": [{"hooks": many_hooks}]}}).to_string();
    std::fs::create_dir_all(repo.join(".claude")).unwrap();
    app.sb
        .commit(&repo, ".claude/settings.json", &settings_json, "hooks");

    compact_large_text(&mut app);
    wait_until(&mut app, |cx| cx.find("council.diff").is_some());
    let list_w_before = app
        .find("council.findings.list")
        .unwrap()
        .bounds()
        .size
        .width;
    fix_click(&mut app, "council.fix");
    wait_until(&mut app, |cx| cx.find("council.fix.accept").is_some());
    assert!(
        app.find("council.diff").is_some(),
        "diff stays mounted while Fix form is open"
    );
    assert_eq!(
        app.find("council.findings.list")
            .unwrap()
            .bounds()
            .size
            .width,
        list_w_before,
        "opening Fix does not jump the findings list width"
    );
    assert_reachable(&mut app, "council.fix.accept");
    assert_reachable(&mut app, "council.fix.cancel");

    app.click("council.fix.accept");
    wait_until(&mut app, |cx| cx.find("council.fix.start").is_some());
    assert_reachable(&mut app, "council.fix.start");
    assert_reachable(&mut app, "council.fix.cancel");

    // Untrusted Fix form also keeps Mark trusted, Fix it yourself, and Cancel pinned.
    app.click("council.fix.cancel");
    wait_until(&mut app, |cx| cx.find("council.fix.form").is_none());
    let path = repo.display().to_string();
    let unmarked = app.update(|_, cx| kernel::council::live::change(cx, |p| p.repos.clear()));
    app.executor().allow_parking();
    app.foreground_executor().block_test(unmarked).unwrap();
    fix_click(&mut app, "council.fix");
    wait_until(&mut app, |cx| cx.find("council.fix.untrusted").is_some());
    app.update(|_, cx| kernel::council::refresh(cx, &path));
    wait_until(&mut app, |cx| cx.find("council.fix.mark").is_some());
    assert_reachable(&mut app, "council.fix.mark");
    assert_reachable(&mut app, "council.fix.yourself");
    assert_reachable(&mut app, "council.fix.cancel");
}

#[gpui_kit::test]
fn council_screen_opens_on_leader_u_moves_drills_and_opens_tab(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let dir = repo(sb, "app");
        copy_round(&dir, "agent-host-plan/15-after-fix");
        copy_round(&dir, "foundation-8-watcher/02-after-fix");
    });
    let cx = &mut app;

    // Leader U opens Council screen and loads rounds via Interest.
    cx.press("secondary-shift-space");
    cx.press("u");
    wait_until(cx, |cx| cx.find(("council.screen.row", 1usize)).is_some());
    assert_eq!(
        cx.find(("council.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("j");
    assert_eq!(
        cx.find(("council.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("ctrl-p");
    assert_eq!(
        cx.find(("council.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    cx.press("right");
    wait_until(cx, |cx| cx.find(("council.rounds.row", 0usize)).is_some());
    cx.press("left");
    assert!(cx.find("council.screen").is_some());
    cx.press("enter");
    assert!(cx.find("council.screen").is_none());
    wait_until(cx, |cx| {
        matches!(
            cx.workspace(|w, _| w.shown().cloned()),
            Some(Doc::CouncilTask { .. })
        )
    });

    // Leader U + Shift+Enter opens the Council dock tab.
    cx.press("secondary-shift-space");
    cx.press("u");
    wait_until(cx, |cx| cx.find("council.screen").is_some());
    cx.press("shift-enter");
    assert!(cx.find("council.screen").is_none());
    wait_until(cx, |cx| cx.find("council.list").is_some());
}

fn description(app: &mut VisualTestContext, id: impl Into<ElementId>) -> String {
    app.find(id)
        .and_then(|e| e.description().map(String::from))
        .unwrap_or_default()
}

#[gpui_kit::test]
fn healthy_participants_fold_into_reported_tooltip_while_degraded_stay_inline(
    cx: &mut TestAppContext,
) {
    let write_round = |repo: &Path, task: &str, round: &str, agents: serde_json::Value| {
        let dir = repo.join(".revmux/tasks").join(task).join(round);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("manifest.json"),
            serde_json::json!({ "profile": "default", "agents": agents }).to_string(),
        )
        .unwrap();
        fs::write(
            dir.join("findings.json"),
            serde_json::json!({
                "sources": {},
                "findings": [{
                    "id": "f1", "title": "Sample finding", "body": "Body",
                    "file": "a.txt", "line": 1, "severity": "major"
                }]
            })
            .to_string(),
        )
        .unwrap();
    };
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        write_round(
            &r,
            "healthy",
            "01-ok",
            serde_json::json!([
                {
                    "name": "bugs", "requested_model": "opus",
                    "actual_model": "claude-opus-9", "degraded": false
                },
                {
                    "name": "security", "requested_model": "sonnet",
                    "actual_model": "claude-sonnet-4", "degraded": false
                }
            ]),
        );
        write_round(
            &r,
            "mixed",
            "01-mixed",
            serde_json::json!([
                {
                    "name": "bugs", "requested_model": "opus",
                    "actual_model": "claude-opus-9", "degraded": false
                },
                {
                    "name": "security", "requested_model": "sonnet",
                    "actual_model": "claude-sonnet-4", "degraded": true, "cause": "timed out"
                }
            ]),
        );
    });

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "healthy", "01-ok");
    wait_until(&mut app, |cx| cx.find("council.reported").is_some());
    assert!(app.find(("council.participant", 0usize)).is_none());
    assert_eq!(
        label(&mut app, "council.reported").as_deref(),
        Some("2/2 reported")
    );
    let tip = description(&mut app, "council.reported");
    assert!(
        tip.contains("bugs · done · claude-opus-9 (actual; requested opus)"),
        "{tip}"
    );
    assert!(tip.contains("security · done · claude-sonnet-4"), "{tip}");

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "mixed", "01-mixed");
    wait_until(&mut app, |cx| {
        cx.find(("council.participant", 0usize)).is_some()
    });
    assert!(app.find(("council.participant", 1usize)).is_none());
    let degraded = label(&mut app, ("council.participant", 0usize)).unwrap();
    assert!(
        degraded.contains("security · degraded") && degraded.contains("timed out"),
        "{degraded}"
    );
    assert_eq!(
        label(&mut app, "council.reported").as_deref(),
        Some("1/2 reported")
    );
    let tip = description(&mut app, "council.reported");
    assert!(
        tip.contains("bugs · done") && tip.contains("security · degraded"),
        "{tip}"
    );
}

#[gpui_kit::test]
fn finding_rows_are_one_line_hide_clean_unverified_and_keep_details_on_hover(
    cx: &mut TestAppContext,
) {
    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use std::collections::BTreeMap;

    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        sb.commit(&r, "a.txt", "one\n", "init");
        let head = sb.git(&r, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &r, "dense-rows", "01-review").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: r.display().to_string(),
                    branch: "main".into(),
                    remote: false,
                    base: "main".into(),
                    base_sha: head.clone(),
                    head_sha: head,
                    of: Default::default(),
                },
                mode: "review".into(),
                trusted: true,
                seats: vec![],
                prompts: BTreeMap::new(),
                cli: None,
                schema: 1,
                limits: vec![],
                priors: vec![],
                untrusted: false,
                budget: None,
                codex: false,
                ask: None,
                depth: Default::default(),
                lenses: vec![],
                session: None,
            })),
        )
        .unwrap();
        rec.append(
            now + 1,
            &Event::Finding {
                participant: "bugs".into(),
                id: "u1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Unverified open bug".into(),
                    body: "Body 1".into(),
                    fix: None,
                    file: "crates/deep/path/watch.rs".into(),
                    line: 42,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 2,
            &Event::Finding {
                participant: "bugs".into(),
                id: "v1".into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "Confirmed bug".into(),
                    body: "Body 2".into(),
                    fix: None,
                    file: "crates/deep/path/session_room.rs".into(),
                    line: 9,
                    end_line: None,
                    quote: "one".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            now + 3,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "v1".into(),
                    verdict: Judged::Confirmed,
                    quote: "one".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
        rec.append(
            now + 4,
            &Event::RunEnded(End::Done {
                gate: Some(Gate::Block),
            }),
        )
        .unwrap();
    });

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "dense-rows", "01-review");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.u1").is_some() && cx.find("council.finding.v1").is_some()
    });

    let u1 = app.find("council.finding.u1").unwrap();
    let v1 = app.find("council.finding.v1").unwrap();
    assert!(u1.bounds().size.height <= ui::theme::room::row() + px(1.));
    assert!(v1.bounds().size.height <= ui::theme::room::row() + px(1.));
    assert_eq!(u1.label(), Some("major · unverified · Unverified open bug"));
    assert!(app.find("council.mark.u1").is_none());
    assert_eq!(
        label(&mut app, "council.mark.v1").as_deref(),
        Some("confirmed · open")
    );
    let title_w = app.update(|w, _| {
        w.within("council.finding.v1")
            .find("title")
            .bounds()
            .size
            .width
    });
    assert!(
        title_w >= ui::theme::control::repo_chip_max(),
        "{title_w:?}"
    );
    let loc = app.find("council.location.u1").unwrap();
    assert_eq!(loc.label(), Some("crates/deep/path/watch.rs:42"));
    assert!((loc.bounds().center().y - u1.bounds().center().y).abs() <= px(2.));
    let tip = description(&mut app, "council.finding.u1");
    assert!(tip.contains("Unverified open bug"), "{tip}");
    assert!(tip.contains("crates/deep/path/watch.rs:42"), "{tip}");
    assert!(tip.contains("major · unverified · open"), "{tip}");
}

#[gpui_kit::test]
fn live_participants_render_as_one_line_rows_hiding_empty_tokens_with_tooltip_details(
    cx: &mut TestAppContext,
) {
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        let finding = json!({"action": "report_finding", "args": {"severity": "major",
            "class": "correctness", "title": "x is one", "body": "It is one.", "file": "a.txt",
            "line": 1, "quote": "let x = 1", "lenses": ["bugs"]}});
        let verdict = json!({"action": "report_verdict", "args": {"finding": "f1-1",
            "verdict": "confirmed", "quote": "let x = 1"}});
        live_mode(
            sb,
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.phase = Phase::Running;
            c.live[0].status = Status::Running;
            c.state.participants[0].actual = Some("claude-opus-9".into());
            c.state.participants[0].activity.clear();
            c.state.participants[0].raised = 0;
            c.state.participants[0].tokens = 0;
            cx.notify();
        });
        w.render_frame(cx);
    });

    let row_texts = |app: &mut VisualTestContext| {
        let id = ElementId::from(("council.participant.live", 0usize));
        app.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .filter(|t| t.visible() && t.path().contains(&id))
                .map(|t| t.text().to_string())
                .collect::<Vec<_>>()
        })
    };

    let row = app.find(("council.participant.live", 0usize)).unwrap();
    assert!(row.bounds().size.height <= ui::theme::room::row() + px(1.));
    let idle = row_texts(&mut app);
    assert!(idle.iter().any(|t| t == "running"), "{idle:?}");
    assert!(
        !idle.iter().any(|t| t.contains("0 tokens") || t == "0"),
        "{idle:?}"
    );
    let tip = description(&mut app, ("council.participant.live", 0usize));
    assert!(
        tip.contains("claude-opus-9 (requested opus)")
            && tip.contains("0 found")
            && tip.contains("attempt 1"),
        "{tip}"
    );

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.participants[0].activity = "Reading watch.rs".into();
            c.state.participants[0].tokens = 4_200;
            cx.notify();
        });
        w.render_frame(cx);
    });
    let active = app.find(("council.participant.live", 0usize)).unwrap();
    assert!(active.bounds().size.height <= ui::theme::room::row() + px(1.));
    let active_texts = row_texts(&mut app);
    assert!(
        active_texts.iter().any(|t| t.contains("Reading watch.rs")),
        "{active_texts:?}"
    );
    let tip = description(&mut app, ("council.participant.live", 0usize));
    assert!(
        tip.contains("4.2 K") && tip.contains("Reading watch.rs"),
        "{tip}"
    );
}

#[gpui_kit::test]
fn stats_rows_are_dense_clickable_rows_without_details_buttons(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/council");
        for task in fs::read_dir(&source).unwrap() {
            for run in fs::read_dir(task.unwrap().path()).unwrap() {
                let run = run.unwrap().path();
                let rel = run.strip_prefix(&source).unwrap();
                let dest = repo.join(".git/detached/council").join(rel);
                fs::create_dir_all(&dest).unwrap();
                fs::copy(run.join("events.jsonl"), dest.join("events.jsonl")).unwrap();
            }
        }
    });
    open_tab(&mut app, "tab.council");
    wait_until(&mut app, |cx| cx.find("council.task.feat").is_some());
    app.click("council.list.stats");
    wait_until(&mut app, |cx| cx.find("council.stats.role.bugs").is_some());

    let row = app.find("council.stats.role.bugs").unwrap().bounds();
    let toggle = app
        .find("council.stats.role.bugs.details")
        .unwrap()
        .bounds();
    assert!(row.size.height <= ui::theme::room::row() + px(6.));
    assert!((toggle.size.width - row.size.width).abs() <= px(1.));
    assert_eq!(
        label(&mut app, "council.stats.role.bugs.details").as_deref(),
        Some("Show details for bugs")
    );

    app.click("council.stats.role.bugs.details");
    assert!(app.find(("council.stats.metric", 0usize)).is_some());
    app.click("council.stats.role.bugs.details");
    assert!(app.find(("council.stats.metric", 0usize)).is_none());
}

#[gpui_kit::test]
fn status_pill_clears_when_the_last_run_ends_between_ticks(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gpui_kit::AppContext;
    use kernel::council::live::{self, Phase};

    struct TickProbe {
        _tick: gpui_kit::Task<()>,
    }

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        let dir = &sb.state.config_dir;
        let mode =
            "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
        write(&dir.join("modes"), [("review.md", mode)]);
        let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait go;act {DONE}\n");
        write(&dir.join("roles"), [("f1.md", role)]);
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    open_tab(&mut app, "tab.repos");
    wait_until(&mut app, |cx| cx.find(("status.council", 0usize)).is_some());

    let active_notifies = Rc::new(Cell::new(0usize));
    let inactive_notifies = Rc::new(Cell::new(0usize));
    let (active_count, inactive_count) = (active_notifies.clone(), inactive_notifies.clone());
    let (_probe, _obs) = app.update(|_, cx| {
        let probe = cx.new(|cx| TickProbe {
            _tick: detached_app::council::live::ticking(cx),
        });
        let obs = cx.observe(&probe, move |_, cx| {
            let active = live::all(cx)
                .iter()
                .any(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running));
            let cell = if active {
                &active_count
            } else {
                &inactive_count
            };
            cell.set(cell.get() + 1);
        });
        (probe, obs)
    });
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    assert!(active_notifies.get() >= 1, "expected tick while active");
    assert_eq!(inactive_notifies.get(), 0);

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    fs::write(app.sb.path("claude/go"), "").unwrap();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| council.read(cx).phase == Phase::Ended)
            && cx.find(("status.council", 0usize)).is_none()
    });

    // A view relying only on ticking still receives one final notify after the last run ends.
    app.executor().advance_clock(Duration::from_secs(1));
    settle(&app);
    assert_eq!(
        inactive_notifies.get(),
        1,
        "ticking must notify once more when active runs drop to empty"
    );
    app.executor().advance_clock(Duration::from_secs(2));
    settle(&app);
    assert_eq!(inactive_notifies.get(), 1);
}

#[gpui_kit::test]
fn status_pill_shows_full_verifier_total_paused_and_offline_states(cx: &mut TestAppContext) {
    use detached_core::council::marks::{BLOCK, Council as Limits, Mark};
    use detached_core::council::mode::Stage;
    use kernel::council::live::{self, Phase, Status};
    use serde_json::json;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "line 1\nline 2\nline 3\nline 4\n", "feat");
        let mark = Mark {
            name: r.display().to_string(),
            ..Mark::default()
        };
        sb.state
            .set_block(
                BLOCK,
                Limits {
                    repos: vec![mark],
                    cap: 3,
                    ..Limits::default()
                },
            )
            .unwrap();
        let finding = |line: u32| {
            let q = format!("line {line}");
            let args = json!({"severity": "major", "class": "correctness",
                "title": format!("issue {line}"), "body": "b", "file": "a.txt",
                "line": line, "quote": q, "lenses": ["bugs"]});
            format!("act {}", json!({"action": "report_finding", "args": args}))
        };
        let finder = format!(
            "{};{};{};{};act {DONE}",
            finding(1),
            finding(2),
            finding(3),
            finding(4)
        );
        live_mode(sb, &finder, &format!("wait go;act {DONE}"));
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());

    let council = app.update(|_, cx| live::all(cx).into_iter().next().unwrap());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            let c = council.read(cx);
            c.state.stage == Some(Stage::Verify)
                && c.state.reported(Stage::Verify) == (0, 3)
                && c.live.iter().filter(|l| l.stage == Stage::Verify).count() == 4
                && c.live
                    .iter()
                    .any(|l| l.stage == Stage::Verify && l.status == Status::Queued)
        }) && cx.find(("status.council", 0usize)).is_some()
    });

    let pill = label(&mut app, ("status.council", 0usize)).unwrap();
    assert!(pill.contains("verify 0/4"), "expected 0/4 in pill: {pill}");
    let rail = label(&mut app, "council.rail").unwrap();
    assert!(rail.contains("verify 0/4"), "expected 0/4 in rail: {rail}");
    let board_step = |app: &mut TestApp| {
        app.update(|_, cx| {
            let scope = kernel::workspace::Workspace::get(cx).scope().id().clone();
            detached_app::chat::board::cards(&scope, detached_core::sessions::MAIN, cx)
                .into_iter()
                .find(|c| matches!(c.kind, detached_app::chat::board::CardKind::Council { .. }))
                .and_then(|c| c.step)
        })
    };
    assert_eq!(board_step(&mut app).as_deref(), Some("Verify 0/4"));

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.state.paused = Some("The budget of 50 tokens is reached: resume to go on".into());
            cx.notify();
        });
        w.render_frame(cx);
    });
    let paused = label(&mut app, ("status.council", 0usize)).unwrap();
    assert!(
        paused.contains("verify 0/4") && paused.contains("paused: The budget of 50 tokens"),
        "{paused}"
    );

    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.offline = Some(1);
            cx.notify();
        });
        w.render_frame(cx);
    });
    let offline = label(&mut app, ("status.council", 0usize)).unwrap();
    assert!(
        offline.contains("verify 0/4") && offline.contains("offline"),
        "{offline}"
    );

    // A stage with 0 participants omits the 0/0 fraction.
    app.update(|w, cx| {
        council.update(cx, |c, cx| {
            c.offline = None;
            c.state.paused = None;
            c.state.stage = Some(Stage::Merge);
            cx.notify();
        });
        w.render_frame(cx);
    });
    let empty_stage = label(&mut app, ("status.council", 0usize)).unwrap();
    assert!(
        empty_stage.contains(": merge,") && !empty_stage.contains("0/0"),
        "{empty_stage}"
    );
    assert_eq!(board_step(&mut app).as_deref(), Some("Merge"));

    fs::write(app.sb.path("claude/go"), "").unwrap();
    app.update(|_, cx| council.update(cx, |c, cx| c.cancel(cx)));
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| council.read(cx).phase == Phase::Ended)
            && cx.find(("status.council", 0usize)).is_none()
    });
}

#[gpui_kit::test]
fn remote_status_pill_marks_stale_on_disconnect_and_clears_when_mirrored_run_ends(
    cx: &mut TestAppContext,
) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_core::council::run::Start;
    use detached_core::error::Error;
    use futures::StreamExt;
    use futures::channel::mpsc;
    use gpui_kit::{AppContext, Subscription, Task};
    use kernel::calls::{self, Pipe};
    use kernel::council::live::{self, Phase};
    use kernel::remote::{LinkState, Remote};

    struct ObserveProbe {
        _runs: Subscription,
    }

    let host = cx.new_app();
    let sb = Sandbox::new();
    claude(&sb, &detached_core::testutil::claude::fake());
    let reviewed = repo(&sb, "reviewed");
    sb.git(&reviewed, &["switch", "-qc", "feat"]);
    sb.commit(&reviewed, "a.txt", "let x = 1\n", "feat");
    mark_trusted(&sb, &reviewed);
    let dir = &sb.state.config_dir;
    let mode =
        "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [("review.md", mode)]);
    let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: wait go;act {DONE}\n");
    write(&dir.join("roles"), [("f1.md", role)]);
    let gate_file = sb.path("claude/go");
    let path = reviewed.display().to_string();
    sb.state.add_folder(None, path.clone()).unwrap();
    let home = sb.state.get_settings().workspaces[0].id.clone();
    let Sandbox { dir: _host, state } = sb;
    host.executor().allow_parking();
    host.update(|cx| kernel::init(Arc::new(state), cx));

    let mut app = open_app_with(cx, |sb| {
        repo(sb, "local");
    });
    let online = Rc::new(Cell::new(true));
    let feeds = Rc::new(RefCell::new(
        Vec::<Task<detached_core::error::Result<()>>>::new(),
    ));
    let (tx, mut rx) = mpsc::unbounded::<Pipe>();
    let served = feeds.clone();
    let _accept = host.update(|cx| {
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let task = cx.update(|cx| calls::serve_local(cx, pipe));
                served.borrow_mut().push(task);
            }
        })
    });
    let flag = online.clone();
    let remote = app.update(|_, cx| {
        let remote = Remote::connect(
            "home".into(),
            home.clone(),
            move || {
                if !flag.get() {
                    return std::future::ready(Err(Error::Other("offline".into())));
                }
                std::future::ready(open_test_pipe(&tx))
            },
            cx,
        );
        detached_app::remote::register_host("Home".into(), remote.clone(), cx);
        remote
    });
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    app.update(|_, cx| detached_app::remote::switch_to_host(remote.clone(), cx));
    settle(&app);

    let scope = app.update(|_, cx| remote.read(cx).scope().clone());
    let start = Start {
        repo: path,
        branch: "feat".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let task = app.update(|_, cx| scope.preview_council(cx, start.clone()));
    let preview = app.foreground_executor().block_test(task).unwrap();
    let task = app.update(|_, cx| {
        scope.start_council(
            cx,
            Start {
                head: Some(preview.subject.head_sha),
                ..start
            },
        )
    });
    let id = app.foreground_executor().block_test(task).unwrap();

    wait_until(&mut app, |cx| {
        cx.update(|_, cx| {
            live::find_in(scope.id(), cx, &id.repo, &id.task, &id.run)
                .is_some_and(|p| p.read(cx).phase == Phase::Running)
        }) && cx.find(("status.council", 0usize)).is_some()
    });
    let live_pill = label(&mut app, ("status.council", 0usize)).unwrap();
    assert!(!live_pill.contains("stale"), "{live_pill}");

    online.set(false);
    feeds.borrow_mut().clear();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Reconnecting)
    });
    wait_until(&mut app, |cx| {
        label(cx, ("status.council", 0usize)).is_some_and(|l| l.contains("· stale"))
    });

    online.set(true);
    app.update(|_, cx| remote.read(cx).retry());
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
            && label(cx, ("status.council", 0usize)).is_some_and(|l| !l.contains("stale"))
    });

    let observed = Rc::new(Cell::new(0usize));
    let count = observed.clone();
    let (_probe, _obs) = app.update(|_, cx| {
        let probe = cx.new(|cx| ObserveProbe {
            _runs: live::observe_runs(cx),
        });
        let obs = cx.observe(&probe, move |_, _| count.set(count.get() + 1));
        (probe, obs)
    });

    fs::write(&gate_file, "").unwrap();
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| live::find_in(scope.id(), cx, &id.repo, &id.task, &id.run).is_none())
            && cx.find(("status.council", 0usize)).is_none()
    });
    assert!(
        observed.get() >= 1,
        "mirrored council update must notify observe_runs"
    );
}

#[gpui_kit::test]
fn ended_council_leaves_live_runs_when_its_tab_closes(cx: &mut TestAppContext) {
    use kernel::council::live;

    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "a.txt", "let x = 1\n", "feat");
        mark_trusted(sb, &r);
        let dir = &sb.state.config_dir;
        let mode =
            "+++\ngraph = [\"find\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
        write(&dir.join("modes"), [("review.md", mode)]);
        let role = format!("+++\nlenses = [\"bugs\"]\n+++\nfake: act {DONE}\n");
        write(&dir.join("roles"), [("f1.md", role)]);
    });

    open_tab(&mut app, "tab.council");
    app.click("council.new");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    app.click("council.form.start");
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    assert_eq!(app.update(|_, cx| live::all(cx).len()), 1);

    let (repo_path, task, round) = app.update(|_, cx| {
        let p = live::all(cx).into_iter().next().unwrap();
        let c = p.read(cx);
        (c.repo.clone(), c.task.clone(), c.run.clone())
    });
    app.update(|w, cx| {
        detached_app::dock::close_docs(|d| matches!(d, Doc::Council { .. }), w, cx);
    });
    wait_until(&mut app, |cx| cx.update(|_, cx| live::all(cx).is_empty()));

    app.workspace(|w, cx| {
        w.show(
            Doc::Council {
                repo: repo_path,
                task,
                round,
            },
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("council.content").is_some());
    assert!(app.update(|_, cx| live::all(cx).is_empty()));
}
