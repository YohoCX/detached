use std::collections::BTreeMap;
use std::path::Path;

use crate::common::*;
use detached_app::{pages, settings};
use detached_core::app_log;
use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
use detached_core::council::run;
use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::doc::Doc;
use kernel::waiting::{Kind, Waiting};

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn seed_council(sb: &Sandbox, repo: &Path, task: &str, round: &str, asker: Option<&str>) {
    let head = sb.git(repo, &["rev-parse", "HEAD"]);
    let dir = run::dir(&sb.state, repo, task, round).unwrap();
    let rec = Record::create(&dir).unwrap();
    let now = detached_core::council::record::now();
    rec.append(
        now,
        &Event::RunStarted(Box::new(Started {
            subject: Subject {
                repo: repo.display().to_string(),
                branch: "feature".into(),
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
    if let Some(session) = asker {
        rec.append(
            now + 1,
            &Event::Asker {
                session: session.into(),
            },
        )
        .unwrap();
    }
    let findings = if asker.is_some() {
        vec![("f1-1", "Agent finding")]
    } else {
        vec![("f1-1", "Missing auth check"), ("f1-2", "Unchecked error")]
    };
    for (idx, (id, title)) in findings.into_iter().enumerate() {
        let step = now + 2 + (idx as i64 * 2);
        rec.append(
            step,
            &Event::Finding {
                participant: "bugs".into(),
                id: id.into(),
                finding: HostFinding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: title.into(),
                    body: format!("Details for {title}"),
                    fix: None,
                    file: "README.md".into(),
                    line: 1,
                    end_line: None,
                    quote: "hello".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        )
        .unwrap();
        rec.append(
            step + 1,
            &Event::Verdict {
                participant: "verify".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: id.into(),
                    verdict: Judged::Confirmed,
                    quote: "hello".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
    }
    rec.append(
        now + 100,
        &Event::RunEnded(End::Done {
            gate: Some(Gate::Block),
        }),
    )
    .unwrap();
}

#[gpui_kit::test]
fn an_error_lands_in_the_settings_log_survives_restart_copies_and_is_cleared(
    cx: &mut TestAppContext,
) {
    let raw = "Push failed\nfatal: https://alice:hunter2@git.example/repo.git rejected";
    let clean = "Push failed\nfatal: https://alice:[redacted]@git.example/repo.git rejected";

    let mut first = cx.new_app();
    let mut app = open_app(&mut first);
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(&mut app, |cx| cx.activity(|a, _| a.log_saved()));
    app.update(|_, cx| kernel::activity::say(raw, true, cx));
    wait_until(&mut app, |cx| cx.activity(|a, _| a.log_saved()));

    app.update(|_, cx| settings::open(cx, "updates"));
    reveal_setting(&mut app, "settings.log.open");
    assert_eq!(label(&mut app, "settings.log").as_deref(), Some("Log"));
    app.click("settings.log.open");
    wait_until(&mut app, |cx| cx.find("settings.log.sheet").is_some());
    assert_eq!(
        label(&mut app, ("settings.log.row", 0usize)).as_deref(),
        Some("Push failed")
    );
    assert!(app.find(("settings.log.copy", 0usize)).is_none());

    app.click(("settings.log.row", 0usize));
    assert!(app.find(("settings.log.copy", 0usize)).is_some());
    app.click(("settings.log.copy", 0usize));
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(clean)
    );
    assert_eq!(
        label(&mut app, ("settings.log.copy", 0usize)).as_deref(),
        Some("Copied")
    );

    app.click(("settings.log.row", 0usize));
    assert!(app.find(("settings.log.copy", 0usize)).is_none());
    app.press("escape");
    assert!(app.find("settings.log.sheet").is_none());
    assert!(app.find("settings").is_some());

    let TestApp { cx: view, sb } = app;
    drop(view);
    drop(first);

    let disk = std::fs::read_to_string(app_log::path(&sb.state.data_dir)).unwrap();
    assert!(!disk.contains("hunter2"), "{disk}");
    assert!(disk.contains("Push failed"), "{disk}");

    let restarted = &mut boot_app(cx, &sb);
    restarted.simulate_resize(size(px(1400.), px(900.)));
    wait_until(restarted, |cx| {
        cx.activity(|a, _| a.log_saved() && !a.log.is_empty())
    });
    restarted.update(|_, cx| settings::open(cx, "updates"));
    reveal_setting(restarted, "settings.log.open");
    restarted.click("settings.log.open");
    wait_until(restarted, |cx| {
        label(cx, ("settings.log.row", 0usize)).as_deref() == Some("Push failed")
    });
    restarted.click(("settings.log.row", 0usize));
    restarted.click(("settings.log.copy", 0usize));
    assert_eq!(
        restarted
            .read_from_clipboard()
            .and_then(|c| c.text())
            .as_deref(),
        Some(clean)
    );
    restarted.click("settings.log.clear");
    wait_until(restarted, |cx| {
        cx.find(("settings.log.row", 0usize)).is_none()
    });
    assert!(restarted.find("settings.log.clear").is_none());
    wait_until(restarted, |cx| cx.activity(|a, _| a.log_saved()));
    let disk = std::fs::read_to_string(app_log::path(&sb.state.data_dir)).unwrap();
    assert!(!disk.contains("Push failed"), "{disk}");
}

#[gpui_kit::test]
fn mod_8_does_nothing_and_saved_events_page_opens_today(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        std::fs::write(
            sb.state.config_dir.join("ui.json"),
            r#"{"menu.kept": ["events"]}"#,
        )
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    assert!(app.update(|w, cx| pages::is_open(pages::TODAY, w, cx)));
    assert!(app.find("page.events").is_none());
    app.click("menu.more");
    assert!(app.find("page.events").is_none());

    app.click("page.history");
    assert!(app.update(|w, cx| pages::is_open(pages::HISTORY, w, cx)));
    app.press("secondary-8");
    assert!(app.update(|w, cx| pages::is_open(pages::HISTORY, w, cx)));
    assert!(app.activity(|a, _| a.notices.is_empty()));

    app.update(|w, cx| pages::open("events", w, cx));
    settle(app);
    assert!(app.update(|w, cx| pages::is_open(pages::TODAY, w, cx)));
    assert!(app.find("today").is_some());
}

#[gpui_kit::test]
fn person_started_council_findings_wait_until_looked_at_while_agent_asked_make_no_notice(
    cx: &mut TestAppContext,
) {
    let mut repo_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        seed_council(sb, &r, "owner-review", "01-review", None);
        seed_council(sb, &r, "agent-review", "01-review", Some("agent-1"));
        repo_path = r.display().to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::council::refresh(cx, &repo_path));

    wait_until(app, |cx| {
        cx.update(|_, cx| {
            Waiting::get(cx).entries().any(|e| {
                matches!(
                    &e.kind,
                    Kind::Council { task, count: 2, .. } if task == "owner-review"
                )
            })
        })
    });
    let entries: Vec<_> = app.update(|_, cx| Waiting::get(cx).entries().cloned().collect());
    assert_eq!(entries.len(), 1, "agent-asked Council makes no notice");
    assert_eq!(label(app, "today").as_deref(), Some("1 mission needs you"));

    app.click("today.open.0");
    wait_until(app, |cx| {
        cx.workspace(|w, cx| {
            matches!(
                w.view(cx).shown(),
                Some(Doc::Council { task, round, .. })
                    if task == "owner-review" && round == "01-review"
            )
        }) && cx.update(|_, cx| Waiting::get(cx).entries().next().is_none())
    });
}
