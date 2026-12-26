#[path = "council/fix.rs"]
mod fix;
#[path = "council/live.rs"]
mod live;

use std::fs;
use std::path::Path;

use crate::common::*;
use gpui_kit::base::test_support::texts;
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{
    Bounds, ClipboardItem, ElementId, Pixels, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, point, px,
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

fn bounds_of(app: &mut TestApp, id: impl Into<ElementId>) -> Bounds<Pixels> {
    app.find(id).unwrap().bounds()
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
    let id = ElementId::from((ElementId::from(("text", line)), side));
    app.find(id).and_then(|e| e.label().map(Into::into))
}

/// `line`, which did not change, stands on both sides where there is room, and once where not.
fn diff_follows_the_width(app: &mut TestApp, line: usize) {
    let sides = move |cx: &mut VisualTestContext| {
        ["old", "new"].map(|side| diff_line(cx, side, line).is_some())
    };
    app.simulate_resize(gpui_kit::size(px(1900.), px(900.)));
    wait_until(app, |cx| sides(cx) == [true, true]);
    app.simulate_resize(gpui_kit::size(px(900.), px(900.)));
    wait_until(app, |cx| sides(cx) == [false, true]);
}

/// The last thing a round can show; the choice itself is not one element for a test.
fn last_mode(cx: &mut VisualTestContext) -> Option<ElementSnapshot> {
    find_in(cx, "council.modes", ("option", 2usize))
}

fn show(app: &mut TestApp, mode: usize) {
    app.update(|w, cx| w.within("council.modes").click(("option", mode), cx));
    settle(app);
}

fn pick(app: &mut TestApp, select: &'static str, option: usize) {
    app.click(select);
    app.update(|w, cx| w.within(("menu", 0usize)).click(("option", option), cx));
    settle(app);
}

/// Picks what a new Council is over.
fn subject(app: &mut TestApp, kind: usize) {
    pick(app, "council.form.subject", kind);
}

fn only(app: &mut TestApp, filter: usize) {
    pick(app, "council.findings.filter", filter);
}

/// Scrolls the findings until `id` is in the middle.
fn bring(app: &mut VisualTestContext, id: impl Into<ElementId>) {
    let list = app.find("council.finding.beside");
    let list = list.or_else(|| app.find("council.findings.list"));
    let list = list.unwrap().bounds();
    let dy = list.center().y - app.find(id).unwrap().bounds().center().y;
    // On the list's edge: a field under its middle would take the wheel.
    app.simulate_event(ScrollEvent {
        position: point(list.left() + px(2.), list.center().y),
        delta: ScrollDelta::Pixels(point(px(0.), dy)),
        ..Default::default()
    });
    settle(app);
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
        assert!(row.label().unwrap().contains("failed"));
        assert!(row.label().unwrap().contains("exited 1"));
    }
    assert!(
        matches!(app.workspace(|w, cx| w.view(cx).shown().cloned()), Some(Doc::Council { round, .. }) if round == "02-after-fix")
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
        cx.find("council.finding.bugs+impl-2").is_some()
    });
    app.click("council.finding.bugs+impl-2");
    wait_until(&mut app, |cx| {
        diff_line(cx, "new", 228).as_deref() == Some("changed line 228")
    });
    assert_eq!(
        app.find("council.diff.range").unwrap().label(),
        Some("Archive has no pinned revisions. Diff: HEAD → working tree.")
    );
    assert!(app.find("council.diff").is_some());
    assert!(app.find("council.run").is_some());
    diff_follows_the_width(&mut app, 229);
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
        cx.find("council.finding.bugs+impl-2").is_some()
    });
    app.click("council.finding.bugs+impl-2");
    wait_until(&mut app, |cx| {
        label(cx, "council.diff.range").is_some_and(|r| r.contains("no pinned revisions"))
    });
    let repo = app.sb.path("repos/reviewed");
    app.sb.git(&repo, &["tag", "reviewed-a", &a]);
    app.sb.git(&repo, &["tag", "reviewed-b", &b]);
    open_tab(&mut app, "tab.council");
    app.click("council.refresh");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        diff_line(cx, "new", 228).as_deref() == Some("reviewed line 228")
    });
    assert_eq!(
        app.find("council.diff.range").unwrap().label(),
        Some(format!("Reviewed range: {a}..{b}").as_str())
    );
    assert_eq!(diff_line(&mut app, "old", 228).as_deref(), Some("line 228"));
    assert_eq!(
        diff_line(&mut app, "new", 228).as_deref(),
        Some("reviewed line 228")
    );
    diff_follows_the_width(&mut app, 229);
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
        app.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::File(loc))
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
        let Some(repo) = cx.workspace(|w, cx| w.view(cx).current().map(String::from)) else {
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
            .contains("agent-host-plan · 1 round")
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
    open_tab(&mut app, "tab.council");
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
    open_tab(&mut app, "tab.council");
    app.click("council.refresh");
    wait_until(&mut app, |cx| cx.find("council.list.stale").is_some());
    let error = app.update(|_, cx| rounds.read(cx).error.clone());
    assert_eq!(label(&mut app, "council.list.stale"), error);
    assert!(app.find("council.task.foundation-8-watcher").is_some());
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| cx.find("council.stale").is_some());
    assert_eq!(label(&mut app, "council.stale"), error);
    assert!(app.find("council.finding.bugs+impl-2").is_some());
}

#[gpui_kit::test]
fn a_finding_in_a_file_with_conflicts_leads_to_where_they_are_resolved(cx: &mut TestAppContext) {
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
        cx.find("council.finding.bugs+impl-2").is_some()
    });
    app.click("council.finding.bugs+impl-2");
    wait_until(&mut app, |cx| cx.find("council.diff.open").is_some());
    bring(&mut app, "council.diff.open");
    app.click("council.diff.open");
    wait_until(&mut app, |cx| cx.find("viewer.conflict").is_some());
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
        matches!(app.workspace(|w, cx| w.view(cx).shown().cloned()), Some(Doc::CouncilTask { task, .. }) if task == "agent-host-plan")
    );
    app.click("council.task.round.15-after-fix");
    app.click("council.task.finding.15-after-fix.risk-1");
    wait_until(&mut app, |cx| cx.find("council.findings").is_some());
    assert!(
        matches!(app.workspace(|w, cx| w.view(cx).shown().cloned()), Some(Doc::Council { round, .. }) if round == "15-after-fix")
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
    show(&mut app, 2);
    assert!(app.find("council.flow").is_some());
    assert_eq!(
        app.update(|_, cx| kernel::ui_state::get::<usize>("council.mode", cx)),
        Some(0)
    );
    show(&mut app, 1);
    assert!(app.find("council.timeline.lane.fit").is_some());
    assert!(app.find("council.timeline.lane.merge").is_some());
    assert!(app.find("council.timeline.lane.verify").is_some());
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "15-after-fix");
    wait_until(&mut app, |cx| cx.find("council.timeline").is_some());
    assert!(app.find("council.findings").is_none());
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "16-codex");
    show(&mut app, 2);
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
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "task", "round");
    wait_until(&mut app, |cx| cx.find("council.finding.second").is_some());
    app.click("council.finding.second");
    let repo = app.sb.path("repos/reviewed");
    let key = format!("council.selection.{}.task.round", repo.display());
    let path = repo.display().to_string();
    let refresh = |app: &mut TestApp| app.update(|_, cx| kernel::council::refresh(cx, &path));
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
    refresh(&mut app);
    wait_until(&mut app, |cx| {
        cx.update(|_, cx| kernel::ui_state::get::<String>(&key, cx)) == Some("first".into())
    });
    wait_until(&mut app, |cx| body(cx, "Body first"));
    assert!(!body(&mut app, "Body second"));
    assert!(app.find("council.diff").is_some());
    write(&repo, &[]);
    refresh(&mut app);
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
    show(&mut app, 2);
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
fn flow_finding_card_wraps_a_long_title_onto_two_lines(cx: &mut TestAppContext) {
    let long_title = "Verify that every background worker retries transient failures cleanly without losing queued work";
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "agent-host-plan/16-codex");
        let path = repo.join(".revmux/tasks/agent-host-plan/16-codex/stages/1-found.json");
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let list = data["findings"].as_array_mut().unwrap();
        list[0]["id"] = "short".into();
        list[0]["title"] = "Short title".into();
        list[1]["id"] = "long".into();
        list[1]["title"] = long_title.into();
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
    });
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "agent-host-plan", "16-codex");
    wait_until(&mut app, |cx| cx.find("council.findings").is_some());
    show(&mut app, 2);
    let short = bounds_of(&mut app, "council.flow.1.short");
    let long = bounds_of(&mut app, "council.flow.1.long");
    assert!(
        long.size.height > short.size.height,
        "long flow title wraps: {long:?} vs {short:?}"
    );
    assert!(
        long.size.height
            <= kit::tokens::height::words() * 3. + kit::tokens::space::XS * 2. + px(2.),
        "long flow title caps at two lines plus severity: {long:?}"
    );
}

#[gpui_kit::test]
fn an_unchanged_file_is_shown_at_the_line_of_its_finding(cx: &mut TestAppContext) {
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
        cx.find("council.finding.bugs+impl-2").is_some()
    });
    app.click("council.finding.bugs+impl-2");
    wait_until(&mut app, |cx| {
        diff_line(cx, "new", 228).as_deref() == Some("line 228")
    });
}

#[gpui_kit::test]
fn a_picked_finding_opens_under_its_row_at_the_top_of_the_list(cx: &mut TestAppContext) {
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
    app.simulate_resize(gpui_kit::size(px(1000.), px(900.)));
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "task", "round");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.finding-0").is_some()
    });
    let row = app.find("council.finding.finding-0").unwrap();
    assert!(row.label().unwrap().contains(&title));
    let list = bounds_of(&mut app, "council.findings.list");
    let detail = bounds_of(&mut app, "council.findings.detail");
    assert!(row.bounds().right() <= list.right());
    assert!(detail.top() >= row.bounds().bottom());
    let h = row.bounds().size.height;
    assert!(h > kit::tokens::height::row(), "long title wraps: {h:?}");
    assert!(
        h <= kit::tokens::height::words() * 2. + kit::tokens::space::XS * 2. + px(2.),
        "long title caps at two lines: {h:?}"
    );
    assert!(app.find("council.finding.finding-1").is_some());
    app.click("council.finding.finding-0");
    assert!(app.find("council.findings.detail").is_none(), "it folds");
    app.click("council.finding.finding-0");
    for (keys, id) in [
        (["j"].as_slice(), "council.finding.finding-1"),
        (&["j", "j"], "council.finding.finding-3"),
    ] {
        keys.iter().for_each(|key| app.press(key));
        settle(&app);
        settle(&app);
        assert!(app.find(id).unwrap().selected() == Some(true));
        let row = bounds_of(&mut app, id);
        assert!(
            (row.top() - list.top()).abs() <= px(2.),
            "{row:?} in {list:?}"
        );
        assert!(bounds_of(&mut app, "council.findings.detail").top() >= row.bottom());
    }
}

#[gpui_kit::test]
fn on_a_wide_page_the_picked_finding_stands_beside_the_list(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let repo = repo(sb, "reviewed");
        copy_round(&repo, "foundation-8-watcher/03-after-fix-retry");
    });
    app.simulate_resize(gpui_kit::size(px(1680.), px(900.)));
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "foundation-8-watcher", "03-after-fix-retry");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.bugs+impl-2").is_some()
    });
    app.click("council.finding.bugs+impl-2");
    settle(&app);
    let row = bounds_of(&mut app, "council.finding.bugs+impl-2");
    let detail = bounds_of(&mut app, "council.findings.detail");
    assert!(detail.left() >= row.right(), "{detail:?} beside {row:?}");
    app.click("council.finding.bugs+impl-2");
    assert!(app.find("council.findings.detail").is_some(), "it stays");

    app.simulate_resize(gpui_kit::size(px(1000.), px(900.)));
    settle(&app);
    let row = bounds_of(&mut app, "council.finding.bugs+impl-2");
    let detail = bounds_of(&mut app, "council.findings.detail");
    assert!(detail.top() >= row.bottom(), "{detail:?} under {row:?}");
    app.click("council.finding.bugs+impl-2");
    assert!(app.find("council.findings.detail").is_none(), "it folds");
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
        ("04", "1 critical, 1 major, 1 minor"),
        ("03", "1 critical, 1 minor"),
        ("02", "1 major, 1 minor"),
        ("01", "1 major"),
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
        matches!(app.workspace(|w, cx| w.view(cx).shown().cloned()), Some(Doc::Council { round, .. }) if round == "03")
    );
    open_tab(&mut app, "tab.council");
    app.click("council.task.thread-history");
    app.click("council.task.open.02");
    settle(&app);
    assert!(
        matches!(app.workspace(|w, cx| w.view(cx).shown().cloned()), Some(Doc::Council { round, .. }) if round == "02")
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
    let bar = bounds_of(&mut app, format!("council.task.bar.{name}"));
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
        assert_eq!(data.ticks[0].label, "0s");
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
        let half_mark = f32::from(kit::tokens::text::body()) / 2.;
        for lane in &data.lanes {
            for diamond in &lane.diamonds {
                assert!(diamond.y - half_mark >= lane.y);
                assert!(
                    diamond.y + half_mark <= lane.y + f32::from(kit::tokens::height::row()) * 2.
                );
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
pub fn live_mode(sb: &Sandbox, finder: &str, verifier: &str) {
    let dir = &sb.state.config_dir;
    let mode = "+++\ngraph = [\"find\", \"verify\"]\nverifiers = [\"sonnet\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [("review.md", mode)]);
    let role = |script: &str| format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {script}\n");
    write(
        &dir.join("roles"),
        [("f1.md", role(finder)), ("verifier.md", role(verifier))],
    );
}

const DONE: &str = r#"{"action": "done", "args": {"nothing_found": false}}"#;

pub fn mark_trusted(sb: &Sandbox, repo: &Path) {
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
                who: Default::default(),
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
                who: Default::default(),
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

    // Dismiss: Cancel and Escape leave it, Enter dismisses and gives the keyboard back to the list.
    app.click("council.dismiss");
    app.click("council.dismiss.cancel");
    assert!(app.find("council.dismiss.cancel").is_none());
    assert!(app.find("council.dismiss").is_some());

    app.click("council.dismiss");
    assert!(app.find("council.dismiss.confirm").is_some());
    app.press("j");
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true),
        "a letter goes into the reason"
    );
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
    only(&mut app, 1);
    assert!(app.find("council.finding.f1").is_none());
    assert_eq!(
        app.find("council.finding.f2").unwrap().selected(),
        Some(true)
    );
    assert!(app.find("council.reopen").is_none());

    only(&mut app, 2);
    assert_eq!(
        app.find("council.finding.f1").unwrap().selected(),
        Some(true)
    );
    assert!(app.find("council.finding.f2").is_none());
    assert!(app.find("council.reopen").is_some());

    only(&mut app, 0);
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
    only(&mut app, 2);
    assert!(app.find("council.findings.empty").is_some());
    assert!(app.find("council.diff").is_none());
}

#[gpui_kit::test]
fn the_outcome_of_a_question_stands_without_findings(cx: &mut TestAppContext) {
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
                who: Default::default(),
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
                who: Default::default(),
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
                    who: Default::default(),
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
    wait_until(&mut app, |cx| last_mode(cx).is_some());
    let header = app.find("council.header").unwrap().bounds();
    let title = app.find("council.title").unwrap().bounds();
    let state = app.find("council.state").unwrap().bounds();
    let modes = last_mode(&mut app).unwrap().bounds();
    assert!(title.right() <= state.left() + px(1.));
    assert!(state.right() <= header.right() + px(1.));
    assert!(
        modes.right() <= header.right() + px(1.),
        "{modes:?} vs {header:?}"
    );

    open_tab(&mut app, "tab.council");
    open_round(&mut app, "branch-task", "01-review");
    wait_until(&mut app, |cx| cx.find("council.detail.sources").is_some());
    let header = app.find("council.header").unwrap().bounds();
    let modes = last_mode(&mut app).unwrap().bounds();
    assert!(
        modes.right() <= header.right() + px(1.),
        "{modes:?} vs {header:?}"
    );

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
    assert!(edits_title.right() <= head.right() + px(1.));
    assert!(edits_empty.top() >= head.bottom());
}

fn description(app: &mut VisualTestContext, id: impl Into<ElementId>) -> String {
    app.find(id)
        .and_then(|e| e.description().map(String::from))
        .unwrap_or_default()
}

#[gpui_kit::test]
fn a_round_says_that_nobody_reported_or_that_some_did_not(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "reviewed");
        for (task, degraded) in [("none", [true, true]), ("some", [true, false])] {
            let dir = r.join(".revmux/tasks").join(task).join("01");
            fs::create_dir_all(&dir).unwrap();
            let agents = degraded.map(|d| {
                serde_json::json!({
                    "name": format!("bugs-{d}"), "requested_model": "opus",
                    "degraded": d, "cause": "timed out"
                })
            });
            let manifest = serde_json::json!({"profile": "default", "agents": agents});
            fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
            let found = r#"{"sources": {}, "findings": []}"#;
            fs::write(dir.join("findings.json"), found).unwrap();
        }
    });
    open_tab(&mut app, "tab.council");
    for (task, word) in [("none", "Failed"), ("some", "Incomplete")] {
        let row = format!("council.task.{task}");
        wait_until(&mut app, |cx| cx.find(row.clone()).is_some());
        let listed = label(&mut app, row).unwrap();
        assert!(listed.contains(&word.to_lowercase()), "{listed}");
        assert!(!listed.contains("nothing found"), "{listed}");
        open_round(&mut app, task, "01");
        wait_until(&mut app, |cx| {
            label(cx, "council.state").as_deref() == Some(word)
        });
        open_tab(&mut app, "tab.council");
    }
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
        degraded.contains("security · failed") && degraded.contains("timed out"),
        "{degraded}"
    );
    assert_eq!(
        label(&mut app, "council.reported").as_deref(),
        Some("1/2 reported")
    );
    let tip = description(&mut app, "council.reported");
    assert!(
        tip.contains("bugs · done") && tip.contains("security · failed"),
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
                who: Default::default(),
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

    app.simulate_resize(gpui_kit::size(px(1200.), px(900.)));
    open_tab(&mut app, "tab.council");
    open_round(&mut app, "dense-rows", "01-review");
    wait_until(&mut app, |cx| {
        cx.find("council.finding.u1").is_some() && cx.find("council.finding.v1").is_some()
    });

    let u1 = app.find("council.finding.u1").unwrap();
    let v1 = app.find("council.finding.v1").unwrap();
    assert!(u1.bounds().size.height <= kit::tokens::height::row() + px(1.));
    assert!(v1.bounds().size.height <= kit::tokens::height::row() + px(1.));
    assert_eq!(u1.label(), Some("major · unverified · Unverified open bug"));
    assert!(app.find("council.mark.u1").is_none());
    assert_eq!(
        label(&mut app, "council.mark.v1").as_deref(),
        Some("confirmed · open")
    );
    let whole =
        app.update(|w, _| (texts(w).iter()).any(|t| t.visible() && t.text() == "Confirmed bug"));
    assert!(whole, "the title is not cut");
    let loc = app.find("council.location.v1").unwrap();
    assert_eq!(loc.label(), Some("crates/deep/path/session_room.rs:9"));
    assert!((loc.bounds().center().y - v1.bounds().center().y).abs() <= px(2.));
    let tip = description(&mut app, "council.finding.u1");
    assert!(tip.contains("Unverified open bug"), "{tip}");
    assert!(tip.contains("crates/deep/path/watch.rs:42"), "{tip}");
    assert!(tip.contains("major · unverified · open"), "{tip}");
}
