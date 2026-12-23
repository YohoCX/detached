use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use crate::common::*;
use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
use detached_core::council::run;
use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
use detached_forge_fake::{Job, Pipeline, Status};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::activity::{Level, Notice, ToastAction, ToastSignal};
use kernel::doc::Doc;

/// Minimal valid 1x1 PNG for Quick Look image preview tests.
const PNG_1X1: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn label(cx: &mut VisualTestContext, id: impl Into<ElementId>) -> Option<String> {
    cx.find(id).and_then(|e| e.label().map(String::from))
}

fn seed_council_finding(sb: &Sandbox, repo: &Path) {
    let head = sb.git(repo, &["rev-parse", "HEAD"]);
    let dir = run::dir(&sb.state, repo, "review-task", "01-review").unwrap();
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
        })),
    )
    .unwrap();
    rec.append(
        now + 1,
        &Event::Finding {
            participant: "bugs".into(),
            id: "f1-1".into(),
            finding: HostFinding {
                severity: Severity::Major,
                class: Class::Correctness,
                title: "Validate group id path".into(),
                body: "Reject path separators before joining store path.".into(),
                fix: Some("ensure!(is_safe_id(id));".into()),
                file: "src/store.rs".into(),
                line: 42,
                end_line: None,
                quote: "self.root.join(id)".into(),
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
                finding: "f1-1".into(),
                verdict: Judged::Confirmed,
                quote: "self.root.join(id)".into(),
                body: None,
                same_as: None,
            },
            earlier: vec![],
        },
    )
    .unwrap();
    rec.append(
        now + 3,
        &Event::RunEnded(End::Done {
            gate: Some(Gate::Block),
        }),
    )
    .unwrap();
}

/// The Log of a repository whose last commit changes, adds and deletes files.
fn quick_look_log(cx: &mut TestAppContext) -> TestApp {
    let mut app = open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let code = |hi| format!("pub fn greet() -> &'static str {{ \"{hi}\" }}\n");
        let before = [
            ("a_code.rs", code("hi")),
            ("d_gone.rs", "fn old() {}\n".into()),
        ];
        sb.commit_files(&r, "before", before);
        write(
            &r,
            [
                ("a_code.rs", code("hello")),
                ("b_guide.md", "# Guide\n\nRendered markdown body.\n".into()),
            ],
        );
        std::fs::write(r.join("c_dot.png"), PNG_1X1).unwrap();
        std::fs::remove_file(r.join("d_gone.rs")).unwrap();
        sb.git(&r, &["add", "-A"]);
        sb.git(&r, &["commit", "-qm", "after"]);
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    open_tab(&mut app, "bottom.Log");
    wait_until(&mut app, |cx| cx.find(("log.row", 0usize)).is_some());
    app.click(("log.row", 0usize));
    app
}

fn draws_line(cx: &mut VisualTestContext, inside: &'static str, wanted: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        !w.within(inside).find_all_by_label(wanted).is_empty()
    })
}

#[gpui_kit::test]
fn quick_look_previews_a_commit(cx: &mut TestAppContext) {
    let app = &mut quick_look_log(cx);
    app.press("space");
    assert!(app.find("ql.peek").is_some_and(|e| e.visible()));
    wait_until(app, |cx| {
        cx.find("ql.commit.diff").is_some()
            && draws_line(
                cx,
                "ql.commit.diff",
                "pub fn greet() -> &'static str { \"hello\" }",
            )
    });
    app.click(("ql.commit.file", 1usize));
    wait_until(app, |cx| {
        draws_line(cx, "ql.commit.diff", "Rendered markdown body.")
    });
    assert_eq!(
        app.find(("ql.commit.file", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("space");
    assert!(app.find("ql.peek").is_none());
}

#[gpui_kit::test]
fn quick_look_steps_through_the_files_of_a_commit_as_diffs_and_whole(cx: &mut TestAppContext) {
    let app = &mut quick_look_log(cx);
    let shows = |cx: &mut VisualTestContext, name: &str| {
        label(cx, "ql.peek").is_some_and(|path| path.ends_with(name))
    };
    wait_until(app, |cx| cx.find(("details.file", 0usize)).is_some());
    app.click(("details.file", 0usize));
    app.press("space");
    assert!(shows(app, "a_code.rs"));
    wait_until(app, |cx| {
        cx.find("ql.diff").is_some()
            && draws_line(
                cx,
                "ql.diff",
                "pub fn greet() -> &'static str { \"hello\" }",
            )
    });
    assert_eq!(label(app, "ql.toggleMode").as_deref(), Some("Full file"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.code").is_some());
    assert_eq!(label(app, "ql.toggleMode").as_deref(), Some("Show diff"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.diff").is_some());

    app.press("right");
    assert!(shows(app, "b_guide.md"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.markdown").is_some());
    app.press("j");
    assert!(shows(app, "c_dot.png"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.image").is_some());

    // A deleted file has no whole one to show.
    app.press("ctrl-n");
    assert!(shows(app, "d_gone.rs"));
    wait_until(app, |cx| cx.find("ql.diff").is_some());
    assert!(app.find("ql.toggleMode").is_none());

    for (key, name) in [
        ("ctrl-p", "c_dot.png"),
        ("k", "b_guide.md"),
        ("left", "a_code.rs"),
    ] {
        app.press(key);
        assert!(shows(app, name), "{key}");
    }
    app.press("enter");
    assert!(app.find("ql.peek").is_none());
    wait_until(app, |cx| cx.find("doc.diff.a_code.rs").is_some());
}

#[gpui_kit::test]
fn a_failed_pipeline_opens_in_place_and_a_council_finding_in_its_tool(cx: &mut TestAppContext) {
    let (mut app, forge, mut seed) = open_forge(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    let gl_repo = app.sb.forge_dir().join("gitlab");
    write(
        &gl_repo,
        [("src/store.rs", "let p = self.root.join(id);\n")],
    );
    app.sb.git(&gl_repo, &["add", "."]);
    app.sb.git(&gl_repo, &["commit", "-qm", "store"]);
    let head_sha = app.sb.git(&gl_repo, &["rev-parse", "origin/feature"]);
    seed_council_finding(&app.sb, &gl_repo);

    // Replace gitlab pipeline with a failed pipeline and failing test output.
    seed.projects[0].pipelines = vec![Pipeline {
        id: 4812,
        r#ref: "feature".into(),
        sha: head_sha,
        status: Status::Failed,
        jobs: vec![Job {
            id: 4813,
            name: "test".into(),
            stage: "test".into(),
            status: Status::Failed,
            log: "running 2 tests\nFAILED owner_socket::handoff\n  assertion failed\ntest result: FAILED. 0 passed; 1 failed\n"
                .into(),
        }],
        source: None,
    }];
    forge.reset(seed);

    let gl_path = app.workspace(|w, cx| {
        let path = w
            .repos()
            .iter()
            .find(|r| r.name == "gitlab")
            .unwrap()
            .path
            .clone();
        w.set_current(Some(path.clone()), cx);
        path
    });
    app.update(|_, cx| {
        kernel::invalidate::status(cx, &gl_path).detach();
        kernel::council::refresh(cx, &gl_path);
    });
    settle(&app);
    app.activity(|a, cx| a.record(Level::Warn, "Disk cache rebuilt", cx));
    act(&mut app, "panel.events");

    wait_until(&mut app, |cx| {
        let labels: Vec<_> = (0..4usize)
            .filter_map(|i| label(cx, ("news.row", i)))
            .collect();
        let has = |of: &str| labels.iter().any(|l| l.contains(of));
        has("CI failed") && has("Council review of") && cx.find(("events.row", 0usize)).is_some()
    });

    let ix = |cx: &mut VisualTestContext, needle: &str| {
        (0..4usize).find(|&i| label(cx, ("news.row", i)).is_some_and(|l| l.contains(needle)))
    };
    let ci = ix(&mut app, "CI failed").unwrap();
    app.click(("news.row", ci));
    let detail = |cx: &mut VisualTestContext| label(cx, ("news.detail", ci)).unwrap_or_default();
    wait_until(&mut app, |cx| {
        detail(cx).contains("FAILED owner_socket::handoff")
    });
    assert!(!detail(&mut app).contains("running 2 tests"));
    app.click("news.browser");
    assert_eq!(
        app.opened_url(),
        Some(format!("{}/group/app/-/jobs/4813", forge.gitlab()))
    );
    app.click("news.whole");
    assert!(detail(&mut app).contains("running 2 tests"));
    app.click(("news.row", ci));
    assert!(app.find(("news.detail", ci)).is_none());

    let council = ix(&mut app, "Council review of").unwrap();
    app.click(("news.row", council));
    wait_until(&mut app, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Council { .. })))
    });
}

#[gpui_kit::test]
fn action_toasts_stack_with_one_action_hover_pauses_and_failures_stay(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    let (ready_id, fail_id) = app.activity(|a, cx| {
        let ready = a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Mission ready to accept".into(),
                body: Some("2 repos · tests green".into()),
                action: Some((
                    "Review".into(),
                    ToastAction::Command("panel.overview".into()),
                )),
                duration_ms: Some(8_000),
                ..Notice::default()
            },
            cx,
        );
        let fail = a.notify(
            Notice {
                level: Level::Error,
                signal: Some(ToastSignal::Fail),
                title: "CI failed · #4812".into(),
                body: Some("2 tests failed".into()),
                action: Some((
                    "Inspect".into(),
                    ToastAction::Command("panel.events".into()),
                )),
                duration_ms: Some(4_000),
                ..Notice::default()
            },
            cx,
        );
        (ready, fail)
    });

    let ready_el = ElementId::from(("notice", ready_id as usize));
    let fail_el = ElementId::from(("notice", fail_id as usize));
    assert!(app.find("notices").is_some_and(|e| e.visible()));
    assert!(app.find(ready_el.clone()).is_some_and(|e| e.visible()));
    assert!(app.find(fail_el.clone()).is_some_and(|e| e.visible()));

    // Hover pauses the auto-dismiss countdown.
    app.update(|w, cx| w.hover(ready_el.clone(), cx));
    settle(app);
    assert!(app.activity(|a, _| a.is_paused(ready_id)));
    assert!(
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find(ready_el.clone()).description().map(String::from)
        })
        .is_some_and(|status| status.ends_with(" · Paused")),
    );

    // Failures stay sticky (no auto-dismiss timer).
    assert_eq!(app.activity(|a, _| a.remaining(fail_id)), None);
    assert_eq!(
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find(fail_el.clone()).description().map(String::from)
        })
        .as_deref(),
        Some("Stays until dismissed")
    );

    // Primary action runs and dismisses the ready toast; failure stays until dismissed.
    app.update(|w, cx| w.within(ready_el.clone()).click("notice.act", cx));
    settle(app);
    assert!(app.find(ready_el).is_none());
    assert!(app.find(fail_el.clone()).is_some_and(|e| e.visible()));

    app.update(|w, cx| w.within(fail_el.clone()).click("close", cx));
    settle(app);
    assert!(app.find(fail_el).is_none());
}

#[gpui_kit::test]
fn toasts_draw_above_settings_and_overlays_and_actionable_info_logs(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    // Open Settings and post an actionable Info toast: toast draws above Settings and is logged.
    app.press("secondary-,");
    wait_until(app, |cx| cx.find("settings").is_some());
    let id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Sync finished".into(),
                body: Some("Updated 1 repo".into()),
                action: Some(("Events".into(), ToastAction::Command("panel.events".into()))),
                duration_ms: Some(10_000),
                ..Notice::default()
            },
            cx,
        )
    });
    let el = ElementId::from(("notice", id as usize));
    assert!(app.find("settings").is_some_and(|e| e.visible()));
    assert!(app.find(el.clone()).is_some_and(|e| e.visible()));
    assert!(app.activity(|a, _| {
        a.log
            .iter()
            .any(|e| e.level == Level::Info && e.text.contains("Sync finished"))
    }));
    app.update(|w, cx| w.within(el.clone()).click("close", cx));
    settle(app);
    assert!(app.find(el).is_none());
    app.press("escape");
    wait_until(app, |cx| cx.find("settings").is_none());

    // It draws and closes over a popup too.
    app.press("secondary-/");
    assert!(app.find("keymap.sheet").is_some_and(|e| e.visible()));
    let over_id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Warn,
                title: "Above sheet".into(),
                duration_ms: Some(10_000),
                ..Notice::default()
            },
            cx,
        )
    });
    let over_el = ElementId::from(("notice", over_id as usize));
    assert!(app.find(over_el.clone()).is_some_and(|e| e.visible()));
    app.update(|w, cx| w.within(over_el.clone()).click("close", cx));
    settle(app);
    assert!(app.find(over_el).is_none());
    assert!(app.find("keymap.sheet").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn a_toast_and_the_events_head_hold_their_bounds_at_130_percent(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        sb.state.change_text_size(|_| 130).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    // Toast with Show in folder keeps identical height on hover at 130%.
    let reveal_path = app.sb.path("repos/api");
    let toast_id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Export finished".into(),
                reveal: Some(reveal_path),
                duration_ms: Some(8_000),
                ..Notice::default()
            },
            cx,
        )
    });
    let toast_el = ElementId::from(("notice", toast_id as usize));
    let before = app.find(toast_el.clone()).unwrap().bounds();
    app.update(|w, cx| w.hover(toast_el.clone(), cx));
    settle(app);
    let after = app.find(toast_el.clone()).unwrap().bounds();
    assert!(
        (before.size.height - after.size.height).abs() <= px(0.5),
        "toast height changed on hover: {before:?} vs {after:?}"
    );
    app.update(|w, cx| w.within(toast_el).click("close", cx));
    settle(app);

    // Events header stays unclipped at narrow width & 130%.
    app.activity(|a, cx| {
        a.record(Level::Error, "err 1", cx);
        a.record(Level::Warn, "warn 1", cx);
    });
    app.simulate_resize(size(px(460.), px(600.)));
    act(app, "panel.events");
    wait_until(app, |cx| cx.find("events.clear").is_some());
    let page_b = app.find("events").unwrap().bounds();
    let clear_b = app.find("events.clear").unwrap().bounds();
    assert!(
        clear_b.left() >= page_b.left() - px(0.5) && clear_b.right() <= page_b.right() + px(0.5),
        "events clear clipped: clear={clear_b:?} page={page_b:?}"
    );
}

#[gpui_kit::test]
fn a_popup_keeps_tab_inside_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));
    let trigger_focus = app.update(|w, cx| w.focused(cx));
    app.update(detached_app::remote::open_connect);
    wait_until(app, |cx| cx.find("remote.connect.sheet").is_some());
    for key in ["tab", "tab", "tab", "tab", "tab", "shift-tab", "shift-tab"] {
        app.press(key);
        let (focus, in_sheet) = app.update(|w, cx| {
            (
                w.focused(cx),
                w.context_stack().iter().any(|c| c.contains("Dialog")),
            )
        });
        assert!(focus.is_some(), "{key} must keep focus on a control");
        assert_ne!(focus, trigger_focus, "{key} must not leave the sheet");
        assert!(in_sheet, "{key} must stay inside the sheet");
    }

    // Closing via Escape returns focus to the trigger.
    app.press("escape");
    assert!(app.find("remote.connect.sheet").is_none());
    assert_eq!(app.update(|w, cx| w.focused(cx)), trigger_focus);
}

#[gpui_kit::test]
fn f_labels_what_was_a_plain_click_target(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    // F labels a former plain-.on_click target (Settings nav row) and activates it.
    app.press("secondary-,");
    wait_until(app, |app| app.find("settings.nav.appearance").is_some());
    app.press("f");
    let code = app.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::snapshots(w)
            .into_iter()
            .find(|node| {
                node.visible()
                    && node.description() == Some("Appearance")
                    && node
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            })
            .and_then(|node| node.label().map(str::to_owned))
            .expect("F must label the Appearance settings nav row")
    });
    for ch in code.chars() {
        app.press(&ch.to_string());
    }
    wait_until(app, |app| app.find("settings.appearance").is_some());
}

#[gpui_kit::test]
fn toasts_stay_reachable_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);

    compact_large_text(app);
    // Toast stack caps height and keeps a tall toast's action button reachable.
    app.activity(|a, cx| {
        a.notify(
            kernel::activity::Notice {
                title: "Build finished with a long diagnostic report title that wraps onto lines"
                    .into(),
                body: Some("Diagnostic line with lots of detail.\n".repeat(40)),
                files: (0..25)
                    .map(|i| format!("crates/app/src/module_{i}.rs"))
                    .collect(),
                signal: Some(kernel::activity::ToastSignal::Fail),
                action: Some((
                    "Open log".into(),
                    kernel::activity::ToastAction::Command("panel.log".into()),
                )),
                ..Default::default()
            },
            cx,
        );
    });
    settle(app);
    wait_until(app, |app| app.find("notice.act").is_some());
    assert_reachable(app, "notice.act");
    assert_reachable(app, "notices");
}

fn picked_shortcut(cx: &mut VisualTestContext) -> Option<String> {
    let row = (0..200usize).map(|n| ("keymap.sheet.row", n));
    let mut picked = row.filter_map(|id| cx.find(id).filter(|e| e.selected() == Some(true)));
    picked.next().and_then(|e| e.label().map(String::from))
}

#[gpui_kit::test]
fn a_list_keeps_its_keys_from_the_window_and_lets_letters_into_the_field(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));
    let mission_hits = Rc::new(Cell::new(0u32));
    let spy = mission_hits.clone();
    let _reg = app.update(|_, cx| {
        detached_app::actions::register(
            cx,
            "mission.new",
            "New mission",
            detached_app::actions::Group::View,
            move |_, _| spy.set(spy.get() + 1),
        )
    });
    app.press("secondary-/");
    let first = picked_shortcut(app).unwrap();

    // Ctrl+N is a new mission on Linux, and the next row in a list.
    app.press("ctrl-n");
    assert_ne!(picked_shortcut(app).unwrap(), first);
    app.press("ctrl-p");
    assert_eq!(picked_shortcut(app).unwrap(), first);
    app.press("j");
    assert_eq!(text_in(app, "chooser.find").unwrap().value(), Some("j"));
    app.press("ctrl-n");
    assert_eq!(mission_hits.get(), 0);

    app.press("secondary-/");
    assert!(app.find("keymap.sheet").is_none());
    app.press("secondary-n");
    assert_eq!(mission_hits.get(), 1);
}

#[gpui_kit::test]
fn a_list_stays_in_its_place_while_it_is_filtered(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));
    app.press("secondary-/");
    let place = |app: &mut VisualTestContext| {
        let list = app.find("keymap.sheet").unwrap().bounds();
        (list.origin, list.size.width)
    };
    let before = place(app);
    app.input("zzz");
    assert!(app.find(("keymap.sheet.row", 0usize)).is_none());
    assert_eq!(place(app), before);
}

#[gpui_kit::test]
fn the_shortcuts_are_found_by_name_and_by_key_run_and_lead_to_their_settings(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    app.press("?");
    assert_eq!(
        label(app, ("keymap.sheet.group", 0usize)).as_deref(),
        Some("Go to")
    );
    app.input("events");
    assert_eq!(
        label(app, ("keymap.sheet.row", 0usize)).as_deref(),
        Some("Events")
    );
    app.press("enter");
    assert!(app.find("keymap.sheet").is_none());
    wait_until(app, |app| app.find("events").is_some());

    app.press("secondary-/");
    app.input(if cfg!(target_os = "macos") {
        "⌘8"
    } else {
        "Ctrl+8"
    });
    assert_eq!(
        label(app, ("keymap.sheet.row", 0usize)).as_deref(),
        Some("Events")
    );
    app.press("escape");
    assert!(app.find("keymap.sheet").is_none());

    app.press("secondary-/");
    app.press("up");
    assert_eq!(picked_shortcut(app).as_deref(), Some("Change the keys…"));
    app.press("enter");
    wait_until(app, |app| app.find("settings.keymap").is_some());
}

#[gpui_kit::test]
fn the_shortcuts_stay_reachable_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    compact_large_text(app);
    app.press("secondary-/");
    assert_reachable(app, "chooser.find");
    assert_reachable(app, ("keymap.sheet.row", 0usize));
    app.press("escape");
    assert!(app.find("keymap.sheet").is_none());
}

#[gpui_kit::test]
fn a_notice_says_how_long_it_stays_and_is_higher_with_a_button(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    let passive_id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Copied to clipboard".into(),
                duration_ms: Some(8_000),
                ..Notice::default()
            },
            cx,
        )
    });
    let passive_el = ElementId::from(("notice", passive_id as usize));
    assert!(app.find(passive_el.clone()).is_some_and(|e| e.visible()));
    assert_eq!(
        app.find(passive_el.clone()).unwrap().description(),
        Some("8s")
    );
    let passive_h = app.find(passive_el.clone()).unwrap().bounds().size.height;

    app.update(|w, cx| w.hover(passive_el.clone(), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    assert!(app.activity(|a, _| a.is_paused(passive_id)));
    assert!(
        app.find(passive_el.clone())
            .unwrap()
            .description()
            .is_some_and(|d| d.ends_with(" · Paused"))
    );
    app.update(|w, cx| {
        w.render_frame(cx);
        let tips: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        assert!(
            tips.iter().any(|t| t.ends_with(" · Paused")),
            "passive toast hover tooltip must show paused status, got {tips:?}"
        );
    });
    app.update(|w, cx| w.within(passive_el).click("close", cx));
    settle(app);

    let action_id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Copied to clipboard".into(),
                action: Some(("Open".into(), ToastAction::Command("panel.events".into()))),
                duration_ms: Some(8_000),
                ..Notice::default()
            },
            cx,
        )
    });
    let action_el = ElementId::from(("notice", action_id as usize));
    let action_h = app.find(action_el).unwrap().bounds().size.height;
    assert!(
        action_h > passive_h,
        "passive toast ({passive_h:?}) should be shorter than actionable ({action_h:?})"
    );
}

#[gpui_kit::test]
fn toast_countdown_re_renders_toast_without_notifying_activity(cx: &mut TestAppContext) {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::AppContext;

    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    let activity_hits = Rc::new(Cell::new(0usize));
    let notice_hits = Rc::new(Cell::new(0usize));
    let (a_seen, n_seen) = (activity_hits.clone(), notice_hits.clone());
    let _obs = app.update(|_, cx| {
        let notices = cx.new(detached_app::notices::Notices::new);
        let a = cx.observe(&kernel::activity::Activity::global(cx), move |_, _| {
            a_seen.set(a_seen.get() + 1)
        });
        let n = cx.observe(&notices, move |_, _| n_seen.set(n_seen.get() + 1));
        (notices, a, n)
    });
    let id = app.activity(|a, cx| {
        a.notify(
            Notice {
                level: Level::Info,
                signal: Some(ToastSignal::Ready),
                title: "Build ready".into(),
                action: Some(("Open".into(), ToastAction::Command("panel.events".into()))),
                duration_ms: Some(4_000),
                ..Notice::default()
            },
            cx,
        )
    });
    settle(app);
    let el = ElementId::from(("notice", id as usize));
    let left = |app: &mut TestApp| {
        app.find(el.clone())
            .and_then(|e| e.description().map(String::from))
    };
    assert_eq!(left(app).as_deref(), Some("4s"));

    activity_hits.set(0);
    notice_hits.set(0);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    assert_eq!(
        activity_hits.get(),
        0,
        "toast ticks must not notify Activity"
    );
    assert_eq!(notice_hits.get(), 4, "toast ticks must notify Notices");
    assert_eq!(left(app).as_deref(), Some("3s"));

    app.executor().advance_clock(Duration::from_secs(3));
    settle(app);
    assert_eq!(activity_hits.get(), 1);
    assert!(app.find(el).is_none());
}

#[gpui_kit::test]
fn places_shows_workspace_badges_live_activity_uniform_rows_and_alt_menu(cx: &mut TestAppContext) {
    use detached_core::api;
    use detached_core::sessions::MAIN;
    use kernel::calls::ScopeId;
    use kernel::chat;
    use kernel::waiting::{Kind as WaitKind, Waiting};

    let mut gate_file = std::path::PathBuf::new();
    let mut repo_a = String::new();
    let mut repo_b = String::new();
    let mut work_ws = String::new();
    let app = &mut open_app_with(cx, |sb| {
        repo_a = repo(sb, "app")
            .canonicalize()
            .unwrap()
            .display()
            .to_string();
        let other = sb.path("work-repos");
        let work_repo = other.join("svc");
        std::fs::create_dir_all(&work_repo).unwrap();
        sb.git(&work_repo, &["init", "-q"]);
        sb.commit(&work_repo, "README.md", "svc\n", "initial");
        repo_b = work_repo.canonicalize().unwrap().display().to_string();
        work_ws = api::save_workspace(&sb.state, "Work".into(), None).unwrap();
        api::add_folder_in(
            &sb.state,
            Some(work_ws.clone()),
            other.display().to_string(),
        )
        .unwrap();
        api::save_workspace(&sb.state, "Open source".into(), None).unwrap();
        step_by_step(sb);
        claude(sb, &detached_core::testutil::claude::fake());
        gate_file = sb.path("claude/places-gate");
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let default_ws = app.workspace(|w, _| w.local_id().workspace.clone());
    let default_scope = ScopeId::local(default_ws.clone());
    let work_scope = ScopeId::local(work_ws.clone());
    let _chats = app.update(|_, cx| {
        let c0 = chat::local(
            default_ws.clone(),
            MAIN.into(),
            repo_a.clone(),
            0,
            vec![],
            cx,
        );
        let c1 = chat::local(
            default_ws.clone(),
            MAIN.into(),
            repo_a.clone(),
            1,
            vec![],
            cx,
        );
        let c2 = chat::local(
            default_ws.clone(),
            MAIN.into(),
            repo_a.clone(),
            2,
            vec![],
            cx,
        );
        let cw = chat::local(work_ws.clone(), MAIN.into(), repo_b.clone(), 0, vec![], cx);
        for c in [&c0, &c1, &cw] {
            c.update(cx, |c, cx| {
                assert!(c.send("wait places-gate; say done", cx))
            });
        }
        c2.update(cx, |c, cx| assert!(c.send("ask", cx)));
        (c0, c1, c2, cw)
    });
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            let working = |s: &ScopeId| {
                chat::all(s, cx)
                    .filter(|c| c.read(cx).state(cx) == chat::State::Working)
                    .count()
            };
            let asks = Waiting::get(cx)
                .entries()
                .filter(|e| matches!(e.kind, WaitKind::Ask { .. }))
                .count();
            working(&default_scope) == 2 && working(&work_scope) == 1 && asks == 1
        })
    });

    app.press("secondary-o");
    wait_until(app, |cx| cx.find("places").is_some());

    assert_eq!(app.find("places").unwrap().bounds().size.width, px(440.));
    assert!(app.find(("places.group", 0usize)).is_none());
    let rows: Vec<_> = (0..12usize)
        .map_while(|n| label(app, ("places.row", n)))
        .collect();
    assert_eq!(
        rows,
        [
            HERE,
            "Default",
            "Work",
            "Open source",
            "New workspace",
            "Connect a machine…",
        ]
    );
    let desc = |app: &mut TestApp, n: usize| {
        app.find(("places.row", n))
            .and_then(|e| e.description().map(String::from))
    };
    assert_eq!(desc(app, 1).as_deref(), Some("2 at work, 1 waits for you"));
    assert_eq!(desc(app, 2).as_deref(), Some("1 at work"));
    assert_eq!(desc(app, 3).as_deref(), Some("no repositories"));
    assert!(app.find("places.current").is_some());

    app.update(|w, cx| {
        w.render_frame(cx);
        let visible: Vec<_> = texts(w)
            .into_iter()
            .filter(|t| t.visible())
            .map(|t| t.text().to_string())
            .collect();
        for sign in ["De", "Wo", "Os"] {
            assert!(
                visible.iter().any(|t| t == sign),
                "missing badge {sign:?} in {visible:?}"
            );
        }
        assert!(
            !visible.iter().any(|t| t == "Aa"),
            "chooser must not show Aa icon text"
        );
    });

    // Uniform row height, and hovering rows never changes height.
    let height = app
        .find(("places.row", 0usize))
        .unwrap()
        .bounds()
        .size
        .height;
    for n in 1..rows.len() {
        assert_eq!(
            app.find(("places.row", n)).unwrap().bounds().size.height,
            height
        );
    }
    for n in [0usize, 1usize] {
        app.update(|w, cx| w.hover(("places.row", n), cx));
        settle(app);
        assert_eq!(
            app.find(("places.row", n)).unwrap().bounds().size.height,
            height
        );
    }

    // Typing keeps the machine head and lights the matching workspace.
    app.input("Open");
    wait_until(app, |cx| {
        label(cx, ("places.row", 0usize)).as_deref() == Some(HERE)
            && cx
                .find(("places.row", 1usize))
                .is_some_and(|e| e.label() == Some("Open source") && e.selected() == Some(true))
    });

    // Alt+Enter opens the workspace rename/delete menu; Esc closes only the menu.
    app.press("alt-enter");
    wait_until(app, |cx| {
        cx.find("places.ws.rename").is_some() && cx.find("places.ws.delete").is_some()
    });
    app.press("escape");
    wait_until(app, |cx| cx.find("places.ws.rename").is_none());
    assert!(app.find("places").is_some());
    app.press("escape");

    let _ = std::fs::write(&gate_file, "");
}

#[gpui_kit::test]
fn places_lists_each_machine_once_folds_offline_and_keeps_head_on_filter(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use detached_app::remote;
    use detached_core::api;
    use detached_core::error::Error;
    use futures::StreamExt;
    use futures::channel::mpsc;
    use kernel::calls;
    use kernel::remote::{LinkState, Remote};

    let mut studio_host = cx.new_app();
    let mut studio_home = open_app_with(&mut studio_host, |sb| {
        repo(sb, "api");
        api::save_workspace(&sb.state, "Alpha".into(), None).unwrap();
    });
    let studio_ws = studio_home.workspace(|w, _| w.local_id().workspace.clone());

    let mut box_host = cx.new_app();
    let mut box_home = open_app_with(&mut box_host, |sb| {
        repo(sb, "old");
        api::save_workspace(&sb.state, "Archive".into(), None).unwrap();
    });
    let box_ws = box_home.workspace(|w, _| w.local_id().workspace.clone());

    let mut client = open_app_with(cx, |sb| {
        repo(sb, "office");
    });
    client.simulate_resize(size(px(1400.), px(900.)));

    let studio = studio_host.read(|server| {
        client.update(|_, cx| {
            let r = Remote::loopback("studio".into(), studio_ws.clone(), server, cx);
            remote::register_host("Studio".into(), r.clone(), cx);
            r
        })
    });

    let online = Rc::new(Cell::new(true));
    let served = Rc::new(RefCell::new(Vec::new()));
    let (tx, mut rx) = mpsc::unbounded();
    let _accept = box_host.update(|cx| {
        let online = online.clone();
        let served = served.clone();
        kernel::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                if online.get() {
                    served
                        .borrow_mut()
                        .push(cx.update(|cx| calls::serve_local(cx, pipe)));
                }
            }
        })
    });
    client.update(|_, cx| {
        let online = online.clone();
        let r = Remote::connect(
            "old-box".into(),
            box_ws,
            move || {
                let pipe = if online.get() {
                    open_test_pipe(&tx)
                } else {
                    Err(Error::Other("offline".into()))
                };
                std::future::ready(pipe)
            },
            cx,
        );
        remote::register_host("OldBox".into(), r, cx);
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            studio.read(cx).state() == &LinkState::Online
                && remote::hosts(cx).iter().any(|h| {
                    h.id == "old-box" && h.state == LinkState::Online && h.workspaces.len() == 2
                })
        })
    });

    online.set(false);
    served.borrow_mut().clear();
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            remote::hosts(cx)
                .iter()
                .any(|h| h.id == "old-box" && h.state == LinkState::Reconnecting)
        })
    });
    client.executor().advance_clock(Duration::from_secs(30));
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            remote::hosts(cx)
                .iter()
                .any(|h| h.id == "old-box" && h.state == LinkState::Down)
        })
    });

    // Each machine stands once, no Machines group, offline host is one row until clicked.
    client.press("secondary-o");
    wait_until(&mut client, |cx| cx.find("places").is_some());
    assert!(client.find(("places.group", 0usize)).is_none());
    let rows = |cx: &mut VisualTestContext| -> Vec<String> {
        (0..20usize)
            .map_while(|n| label(cx, ("places.row", n)))
            .collect()
    };
    let all = rows(&mut client);
    assert_eq!(all.iter().filter(|l| l.as_str() == HERE).count(), 1);
    assert_eq!(all.iter().filter(|l| l.as_str() == "Studio").count(), 1);
    assert_eq!(all.iter().filter(|l| l.as_str() == "OldBox").count(), 1);
    assert!(all.iter().any(|l| l == "Alpha"));
    assert!(
        !all.iter().any(|l| l == "Archive"),
        "offline machine must stay one row until opened, got {all:?}"
    );

    let old_box = row_of(&mut client, "places.row", "OldBox").unwrap();
    client.click(old_box.clone());
    wait_until(&mut client, |cx| {
        row_of(cx, "places.row", "Archive").is_some()
    });
    let archive = row_of(&mut client, "places.row", "Archive").unwrap();
    assert_eq!(client.find(archive).unwrap().description(), None);

    client.click(old_box);
    wait_until(&mut client, |cx| {
        row_of(cx, "places.row", "Archive").is_none()
    });

    // Filtering keeps the machine head and lights the matching workspace.
    client.input("Alpha");
    wait_until(&mut client, |cx| {
        let got = rows(cx);
        got.len() >= 2
            && got[..2] == ["Studio", "Alpha"]
            && !got.iter().any(|l| l == HERE || l == "OldBox")
            && cx
                .find(("places.row", 1usize))
                .is_some_and(|e| e.selected() == Some(true))
    });
    client.press("escape");

    // Alt+Enter on a machine opens its menu and lets the user rename it.
    client.press("secondary-o");
    client.input("OldBox");
    wait_until(&mut client, |cx| {
        label(cx, ("places.row", 0usize)).as_deref() == Some("OldBox")
            && cx
                .find(("places.row", 0usize))
                .is_some_and(|e| e.selected() == Some(true))
    });
    client.press("alt-enter");
    wait_until(&mut client, |cx| cx.find("places.machine.rename").is_some());
    client.click("places.machine.rename");
    wait_until(&mut client, |cx| cx.find("places.name.field").is_some());
    client.input("Lab");
    client.press("enter");
    wait_until(&mut client, |cx| cx.find("places.name").is_none());
    client.press("secondary-o");
    wait_until(&mut client, |cx| row_of(cx, "places.row", "Lab").is_some());
    assert_eq!(row_of(&mut client, "places.row", "OldBox"), None);
}
