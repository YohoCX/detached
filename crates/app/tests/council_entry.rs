//! Starting Council from an MR page and from a markdown plan file, plus workspace trust across rename.

use std::path::Path;

use crate::common::*;
use detached_app::settings;
use detached_core::council::marks::{self, Council, Mark};
use detached_forge_fake::{Forge, Kind, Mr, MrState, Project, Seed};
use gpui_kit::TestAppContext;
use gpui_kit::test::TestWindowExt;
use kernel::calls::WorkspaceEdit;
use kernel::doc::{Doc, Location};
use serde_json::json;

const DONE: &str = r#"{"action": "done", "args": {"nothing_found": false}}"#;

fn subject_checked(app: &mut TestApp, kind: usize) -> Option<bool> {
    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.subject").find(kind).checked()
    })
}

fn form_item(app: &mut TestApp) -> Option<String> {
    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.item")
            .find("input-state")
            .value()
            .map(str::to_owned)
    })
}

fn write_mode(sb: &Sandbox, mode_file: &str, finder: &str, verifier: &str) {
    let dir = &sb.state.config_dir;
    let mode = "+++\ngraph = [\"find\", \"verify\"]\nverifiers = [\"sonnet\"]\n[[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    write(&dir.join("modes"), [(mode_file, mode)]);
    let role = |script: &str| format!("+++\nlenses = [\"bugs\"]\n+++\nfake: {script}\n");
    write(
        &dir.join("roles"),
        [("f1.md", role(finder)), ("verifier.md", role(verifier))],
    );
}

fn mark_trusted(sb: &Sandbox, repo: &Path) {
    marks::change(&sb.state, |p| {
        p.repos.push(Mark {
            name: repo.display().to_string(),
            ..Mark::default()
        });
    })
    .unwrap();
}

fn mr_fixture(sb: &Sandbox) -> Forge {
    let r = repo(sb, "reviewed");
    let (bare, seed_dir) = (sb.path("origin.git"), sb.path("seed"));
    let path = |p: &Path| p.display().to_string();
    sb.git(
        sb.dir.path(),
        &["clone", "-q", "--bare", &path(&r), &path(&bare)],
    );
    sb.git(
        sb.dir.path(),
        &["clone", "-q", &path(&bare), &path(&seed_dir)],
    );
    let head = sb.commit(&seed_dir, "a.txt", "let x = 1\n", "mr");
    sb.git(
        &seed_dir,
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
    let f = forge(
        sb,
        Seed {
            user: "tester".into(),
            projects: vec![project],
        },
    );
    let origin = format!("{}/group/app.git", f.gitlab());
    sb.git(&r, &["remote", "add", "origin", &origin]);
    mark_trusted(sb, &r);
    f
}

#[gpui_kit::test]
fn starts_council_from_an_mr_page(cx: &mut TestAppContext) {
    let mut forged = None;
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        forged = Some(mr_fixture(sb));
        let finding = json!({
            "action": "report_finding",
            "args": {
                "severity": "major",
                "class": "correctness",
                "title": "x is one",
                "body": "It is one.",
                "file": "a.txt",
                "line": 1,
                "quote": "let x = 1",
                "lenses": ["bugs"]
            }
        });
        let verdict = json!({
            "action": "report_verdict",
            "args": {
                "finding": "f1-1",
                "verdict": "confirmed",
                "quote": "let x = 1"
            }
        });
        write_mode(
            sb,
            "review.md",
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );
    });
    let _forged = forged;
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: repo_path.clone(),
                number: 7,
            },
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("mr.council").is_some());
    app.click("mr.council");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    assert_eq!(subject_checked(&mut app, 1), Some(true));
    assert_eq!(form_item(&mut app).as_deref(), Some("7"));
    app.update(|w, cx| {
        w.render_frame(cx);
        w.within("council.form.mode").click(1usize, cx)
    });
    settle(&app);
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    assert!(app.find("council.form").is_none());
    assert!(matches!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Council { ref task, .. }) if task == "mr_7"
    ));
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
}

#[gpui_kit::test]
fn hides_mr_council_button_on_read_only_repo(cx: &mut TestAppContext) {
    let mut forged = None;
    let mut app = open_app_with(cx, |sb| {
        forged = Some(mr_fixture(sb));
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let r = sb.path("repos/reviewed").display().to_string();
        detached_core::knowledge::set_read_only(&sb.state, &ws, r, true).unwrap();
    });
    let _forged = forged;
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::Mr {
                repo: repo_path.clone(),
                number: 7,
            },
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("mr.title").is_some());
    assert!(app.find("mr.council").is_none());
}

#[gpui_kit::test]
fn starts_council_from_a_markdown_file(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "reviewed");
        sb.git(&r, &["switch", "-qc", "feat"]);
        sb.commit(&r, "PLAN.md", "# Plan\n\nShip council entry.\n", "plan");
        sb.commit(&r, "notes.txt", "plain text\n", "notes");
        mark_trusted(sb, &r);
        let finding = json!({
            "action": "report_finding",
            "args": {
                "severity": "major",
                "class": "correctness",
                "title": "missing edge case",
                "body": "Check renamed workspaces.",
                "file": "PLAN.md",
                "line": 1,
                "quote": "# Plan",
                "lenses": ["bugs"]
            }
        });
        let verdict = json!({
            "action": "report_verdict",
            "args": {
                "finding": "f1-1",
                "verdict": "confirmed",
                "quote": "# Plan"
            }
        });
        write_mode(
            sb,
            "plan-review.md",
            &format!("act {finding};act {DONE}"),
            &format!("act {verdict};act {DONE}"),
        );
    });
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    app.workspace(|w, cx| {
        w.show(
            Doc::File(Location {
                repo: repo_path.clone(),
                rev: None,
                path: "notes.txt".into(),
                line: None,
                doc: None,
            }),
            cx,
        );
    });
    wait_until(&mut app, |cx| {
        cx.find("viewer.name")
            .is_some_and(|e| e.label() == Some("notes.txt"))
    });
    assert!(app.find("viewer.council").is_none());

    app.workspace(|w, cx| {
        w.show(
            Doc::File(Location {
                repo: repo_path.clone(),
                rev: Some("HEAD".into()),
                path: "PLAN.md".into(),
                line: None,
                doc: None,
            }),
            cx,
        );
    });
    wait_until(&mut app, |cx| {
        cx.find("viewer.place")
            .is_some_and(|e| e.label() == Some("reviewed @ HEAD"))
    });
    assert!(app.find("viewer.council").is_none());

    app.workspace(|w, cx| {
        w.show(
            Doc::File(Location {
                repo: repo_path.clone(),
                rev: None,
                path: "PLAN.md".into(),
                line: None,
                doc: None,
            }),
            cx,
        );
    });
    wait_until(&mut app, |cx| cx.find("viewer.council").is_some());
    app.click("viewer.council");
    wait_until(&mut app, |cx| {
        cx.find("council.form.trust").is_some() && ready(cx, "council.form.start")
    });
    assert_eq!(subject_checked(&mut app, 3), Some(true));
    assert_eq!(form_item(&mut app).as_deref(), Some("PLAN.md"));
    app.click("council.form.start");
    wait_until(&mut app, |cx| cx.find("council.live").is_some());
    assert!(app.find("council.form").is_none());
    assert!(matches!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Council { ref task, .. }) if task == "doc_PLAN.md"
    ));
    wait_watched(&mut app, |cx| cx.find("council.ended").is_some());
    wait_until(&mut app, |cx| cx.find("council.finding.f1-1").is_some());
}

#[gpui_kit::test]
fn workspace_trust_persists_across_workspace_rename(cx: &mut TestAppContext) {
    let mut app = open_app_with(cx, |sb| {
        let _ = repo(sb, "reviewed");
    });
    let repo_path = app.sb.path("repos/reviewed").display().to_string();
    let ws_id = app.workspace(|w, _| w.scope().id().workspace.clone());
    app.update(|_, cx| settings::open(cx, "workspace"));
    reveal_setting(&mut app, "settings.workspace.trust");
    app.click("settings.workspace.trust");
    wait_until(&mut app, |cx| {
        cx.settings(|s| {
            s.block::<Council>(marks::BLOCK)
                .is_some_and(|c| c.workspaces.iter().any(|m| m.name == ws_id))
        })
    });
    wait_until(&mut app, |cx| cx.find("settings.workspace.forks").is_some());

    let rename = app.update(|_, cx| {
        let scope = kernel::workspace::Workspace::get(cx).scope().clone();
        scope.edit_workspace(
            cx,
            WorkspaceEdit::Save {
                name: "Renamed".into(),
                from: Some(ws_id.clone()),
            },
        )
    });
    app.foreground_executor().block_test(rename).unwrap();
    wait_until(&mut app, |cx| {
        cx.workspace(|w, cx| w.name(cx) == Some("Renamed"))
    });
    wait_until(&mut app, |cx| {
        cx.find(("settings.workspace.row", 0usize))
            .is_some_and(|e| e.label() == Some("Renamed"))
    });
    assert!(app.find("settings.workspace.forks").is_some());
    assert!(app.update(|_, cx| marks::covers(kernel::core(cx), &repo_path)));
}
