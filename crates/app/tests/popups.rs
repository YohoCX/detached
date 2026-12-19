use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::common::*;
use detached_app::{chat, shell};
use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
use detached_core::council::run;
use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
use detached_core::sessions;
use detached_forge_fake::{Job, Pipeline, Status};
use gpui_kit::base::test_support::texts;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{ElementId, TestAppContext, VisualTestContext, px, size};
use kernel::activity::{Level, Notice, ToastAction, ToastSignal};
use kernel::doc::Doc;
use kernel::session::Answer;
use kernel::waiting::{Kind, Waiting};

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

fn worktree(sb: &Sandbox, name: &str, branch: &str) -> PathBuf {
    let main = repo(sb, name);
    sb.git(&main, &["update-ref", "refs/remotes/origin/HEAD", "HEAD"]);
    let tree = sb.path(&format!("{name}-{branch}"));
    sb.git(
        &main,
        &["worktree", "add", "-b", branch, &tree.display().to_string()],
    );
    tree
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

#[gpui_kit::test]
fn mission_peek_opens_from_card_and_space_steps_cards_and_opens_room(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (repo, branch, title) in [
            ("api", "renewal", "Renewal"),
            ("web", "checkout", "Checkout"),
        ] {
            let tree = worktree(sb, repo, branch);
            sb.commit(&tree, "work.txt", "done\n", "session work");
            sessions::adopt(&sb.state, &ws, title, &[tree.display().to_string()]).unwrap();
        }
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.ready.1").is_some());

    app.click("overview.ready.0");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    assert_eq!(label(app, "mission.peek.title").as_deref(), Some("Renewal"));
    assert_eq!(label(app, "mission.peek.pos").as_deref(), Some("1 / 2"));

    app.press("down");
    assert_eq!(
        label(app, "mission.peek.title").as_deref(),
        Some("Checkout")
    );
    assert_eq!(label(app, "mission.peek.pos").as_deref(), Some("2 / 2"));

    app.press("space");
    assert!(app.find("mission.peek").is_none());
    assert_eq!(app.find("overview.ready.1").unwrap().selected(), Some(true));

    app.press("space");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "mission.peek.title").as_deref(),
        Some("Checkout")
    );

    app.press("up");
    assert_eq!(label(app, "mission.peek.title").as_deref(), Some("Renewal"));

    app.press("j");
    assert_eq!(
        label(app, "mission.peek.title").as_deref(),
        Some("Checkout")
    );
    app.press("k");
    assert_eq!(label(app, "mission.peek.title").as_deref(), Some("Renewal"));
    app.press("ctrl-n");
    assert_eq!(
        label(app, "mission.peek.title").as_deref(),
        Some("Checkout")
    );
    app.press("ctrl-p");
    assert_eq!(label(app, "mission.peek.title").as_deref(), Some("Renewal"));

    app.click("mission.peek.accept");
    assert!(app.find("mission.peek").is_none());
    assert!(app.find("review.page").is_some_and(|e| e.visible()));
    assert!(
        (0..2usize).any(|i| app
            .find(("review.session", i))
            .is_some_and(|row| { row.selected() == Some(true) && row.label() == Some("Renewal") }))
    );

    app.click("rail.overview");
    app.click("overview.ready.1");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    app.press("enter");
    assert!(app.find("mission.peek").is_none());
    assert!(app.find("session.overview").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn ask_sheet_shows_full_command_workspace_checkout_and_always_scope(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    let command = format!("echo {}", "whole command ".repeat(30).trim_end());
    let input = serde_json::json!({"command": command, "description": "A full permission payload"});
    app.update(|_, cx| {
        chat::ask(
            repo_path.clone(),
            format!("wait ask-gate; ask Bash {input}"),
            cx,
        )
    });
    wait_until(app, |cx| cx.find("doc.chat").is_some());
    std::fs::write(app.sb.path("claude/ask-gate"), "").unwrap();
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo_path, 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == chat::State::Waiting)
        })
    });

    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 1 of 1")
    );
    let header_left = app.find("ask.sheet.headerLeft").unwrap().bounds();
    let kicker = app.find("ask.sheet.kicker").unwrap().bounds();
    assert!(
        (header_left.right() - kicker.right()).abs() <= px(1.),
        "header should not include a duplicate wait-type tag after kicker: header_left={header_left:?} kicker={kicker:?}"
    );
    assert_eq!(
        label(app, "ask.sheet.command"),
        Some(format!("{command}\ndescription: A full permission payload"))
    );
    assert!(label(app, "ask.sheet.workspace").is_some_and(|s| s.contains("Default")));
    assert!(label(app, "ask.sheet.checkout").is_some_and(|s| s.contains("api")));
    assert_eq!(
        label(app, "ask.sheet.alwaysScope").as_deref(),
        Some("Always allows this exact command in this session.")
    );

    app.press("a");
    wait_until(app, |cx| cx.find("ask.sheet").is_none());
    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you"));
}

#[gpui_kit::test]
fn the_ask_sheet_keeps_its_selection_when_an_earlier_ask_is_answered(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let checkouts =
        app.workspace(|w, _| w.repos().iter().map(|r| r.path.clone()).collect::<Vec<_>>());
    for (i, repo) in checkouts.into_iter().enumerate() {
        let input = serde_json::json!({"file_path": format!("request-{i}.txt"), "content": "n"});
        app.update(|_, cx| chat::ask(repo, format!("ask Write {input}"), cx));
    }
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().count() == 2)
    });
    let asks = app.update(|_, cx| {
        Waiting::get(cx)
            .entries()
            .filter_map(|e| match &e.kind {
                Kind::Ask { id, session, .. } => Some((id.clone(), session.upgrade().unwrap())),
                _ => None,
            })
            .collect::<Vec<_>>()
    });

    app.press("secondary-j");
    let first = label(app, "ask.sheet.command").unwrap();
    app.press("right");
    let second = label(app, "ask.sheet.command").unwrap();
    assert_ne!(first, second);
    app.update(|_, cx| {
        asks[0]
            .1
            .update(cx, |s, cx| s.answer(&asks[0].0, Answer::Rejected, cx))
            .unwrap();
    });
    wait_until(app, |app| {
        label(app, "ask.sheet.kicker").as_deref() == Some("Needs you · 1 of 1")
    });
    assert_eq!(label(app, "ask.sheet.command"), Some(second));
    app.press("a");
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_none())
    });
    app.update(|_, cx| {
        use kernel::session::Item;
        assert!(asks[1].1.read(cx).items.iter().any(|item| {
            matches!(item, Item::Ask { id, answer: Answer::Once, .. } if id == &asks[1].0)
        }));
    });
}

#[gpui_kit::test]
fn the_ask_sheet_sends_multiple_choices_and_custom_text_in_place(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo.clone(), "question multi".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });
    app.click("rail.overview");
    app.press("secondary-j");
    assert_eq!(
        label(app, "ask.sheet.allow").as_deref(),
        Some("Send answer")
    );
    let left = app.find("ask.sheet.option.0.0").unwrap();
    let right = app.find("ask.sheet.option.0.1").unwrap();
    assert_eq!(left.description(), Some("l"));
    assert!(left.bounds().bottom() <= right.bounds().top());
    assert_eq!(left.bounds().left(), right.bounds().left());
    app.click("ask.sheet.option.0.0");
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(true)
    );
    app.click("ask.sheet.option.0.1");
    app.click(("ask.sheet.other", 0usize));
    app.input("Somewhere");
    app.press("enter");
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|chat| {
                chat.read(cx).feed(cx).any(|(_, item)| {
                    matches!(item, kernel::session::Item::Text(t) if t.contains("Left, Right, Somewhere"))
                })
            })
        })
    });
    assert!(app.find("overview.page").is_some());
}

#[gpui_kit::test]
fn ask_sheet_question_requires_explicit_choice_ignores_a_and_uses_digits_and_enter(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo.clone(), "question".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });

    app.click("rail.overview");
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(false)
    );
    assert_eq!(
        app.find("ask.sheet.option.0.1").unwrap().selected(),
        Some(false)
    );
    assert_eq!(app.find("ask.sheet.allow").unwrap().disabled(), Some(true));

    app.press("a");
    app.press("enter");
    assert!(app.update(|_, cx| Waiting::get(cx).entries().next().is_some()));

    app.press("2");
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(false)
    );
    assert_eq!(
        app.find("ask.sheet.option.0.1").unwrap().selected(),
        Some(true)
    );
    assert_eq!(app.find("ask.sheet.allow").unwrap().disabled(), None);

    app.press("a");
    assert!(app.update(|_, cx| Waiting::get(cx).entries().next().is_some()));

    app.press("enter");
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 0, cx).is_some_and(|chat| {
                chat.read(cx).feed(cx).any(|(_, item)| {
                    matches!(item, kernel::session::Item::Text(t) if t.contains("Right"))
                })
            })
        })
    });
}

#[gpui_kit::test]
fn ask_sheet_enter_works_over_review_and_multi_question_digits_handle_multi_and_free(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());

    // Enter submits AskSheet question even while Review is the active view.
    app.update(|_, cx| chat::ask(repo.clone(), "question".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });
    app.click("rail.review");
    assert!(app.find("review.page").is_some());
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    // Ctrl+N/P on a single-question ask must not leak to global Mod+N/Mod+P chords.
    app.press("ctrl-n");
    app.press("ctrl-p");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    app.press("2");
    app.press("enter");
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_none())
    });
    app.press("escape");

    // Multi-select Q0 stays active across digits; Down moves to Q1; digits can revise Q1.
    app.update(|_, cx| chat::ask(repo.clone(), "question multi-two".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });
    app.press("secondary-j");
    app.press("1");
    app.press("2");
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(true)
    );
    assert_eq!(
        app.find("ask.sheet.option.0.1").unwrap().selected(),
        Some(true)
    );
    assert_eq!(
        app.find("ask.sheet.option.1.0").unwrap().selected(),
        Some(false)
    );
    app.press("j");
    app.press("2");
    assert_eq!(
        app.find("ask.sheet.option.1.1").unwrap().selected(),
        Some(true)
    );
    app.press("k");
    app.press("ctrl-n");
    app.press("1");
    assert_eq!(
        app.find("ask.sheet.option.1.0").unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-p");
    app.press("1");
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(false)
    );
    app.press("1");
    assert_eq!(
        app.find("ask.sheet.option.0.0").unwrap().selected(),
        Some(true)
    );
    app.press("enter");
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 1, cx).is_some_and(|chat| {
                chat.read(cx).feed(cx).any(|(_, item)| {
                    matches!(item, kernel::session::Item::Text(t)
                        if t.contains("Left, Right") && t.contains("Up"))
                })
            })
        })
    });
    app.press("escape");

    // Free-text Q0 (no options) is skipped by digits so Q1 responds, and secondary-enter submits from Other….
    app.update(|_, cx| chat::ask(repo.clone(), "question free-two".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });
    app.press("secondary-j");
    app.press("2");
    assert_eq!(
        app.find("ask.sheet.option.1.1").unwrap().selected(),
        Some(true)
    );
    app.click(("ask.sheet.other", 0usize));
    app.input("Custom");
    app.press("secondary-enter");
    wait_until(app, |app| {
        app.update(|_, cx| {
            chat::find(&repo, 2, cx).is_some_and(|chat| {
                chat.read(cx).feed(cx).any(|(_, item)| {
                    matches!(item, kernel::session::Item::Text(t)
                        if t.contains("Custom") && t.contains("Down"))
                })
            })
        })
    });
}

#[gpui_kit::test]
fn the_background_hud_answers_and_goes_away_when_the_queue_clears(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let repo = app.workspace(|w, _| w.repos()[0].path.clone());
    let main = app.update(|w, cx| {
        shell::start_waiting_alerts(cx);
        chat::ask(repo, "ask Bash {\"command\":\"echo waiting\"}".into(), cx);
        w.window_handle()
    });
    let hud = |app: &mut VisualTestContext| {
        app.update(|_, cx| cx.windows().into_iter().find(|w| *w != main))
    };
    wait_until(app, |app| hud(app).is_some());
    let mut popup = VisualTestContext::from_window(hud(app).unwrap(), cx);
    assert_eq!(
        label(&mut popup, "ask.sheet.command").as_deref(),
        Some("echo waiting")
    );
    popup.click("ask.sheet.allow");
    wait_until(app, |app| hud(app).is_none());
    assert!(app.update(|_, cx| Waiting::get(cx).entries().next().is_none()));
}

#[gpui_kit::test]
fn quick_look_previews_code_markdown_image_diff_and_commit_and_opens_tab(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(
            &r,
            [
                ("a_code.rs", "pub fn greet() -> &'static str { \"hi\" }\n"),
                ("b_guide.md", "# Guide\n\nRendered markdown body.\n"),
            ],
        );
        std::fs::write(r.join("c_dot.png"), PNG_1X1).unwrap();
        sb.git(&r, &["add", "."]);
        sb.git(&r, &["commit", "-qm", "add code markdown image"]);
        write(
            &r,
            [(
                "a_code.rs",
                "pub fn greet() -> &'static str { \"hello\" }\n",
            )],
        );
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click("sessions.row.main");
    wait_until(app, |cx| cx.find("tree.rows").is_some());

    // Find a_code.rs in the file tree, select it, and press Space for Quick Look.
    let find_tree_row = |cx: &mut VisualTestContext, name: &str| {
        (0..12usize).find(|&i| label(cx, ("tree.row", i)).as_deref() == Some(name))
    };
    wait_until(app, |cx| find_tree_row(cx, "a_code.rs").is_some());
    let code_row = find_tree_row(app, "a_code.rs").unwrap();
    let repo = app.workspace(|w, _| w.session_current().unwrap().to_owned());
    let (started, release) = detached_core::testutil::hold_file_read(&repo, "a_code.rs");
    app.click(("tree.row", code_row));
    wait_until(app, |_| started.try_recv().is_ok());
    app.press("space");
    assert!(app.find("ql.peek").is_some_and(|e| e.visible()));
    assert!(label(app, "ql.path").is_some_and(|p| p.ends_with("a_code.rs")));
    wait_until(app, |cx| cx.find("ql.code").is_some());
    release.send(()).unwrap();
    wait_until(app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("input-state").into_iter().any(|e| {
                e.path().contains(&ElementId::from("viewer.code"))
                    && e.value().is_some_and(|text| text.contains("\"hello\""))
            })
        })
    });

    // Step to markdown sibling and then image sibling.
    app.press("right");
    assert_eq!(label(app, "ql.path").as_deref(), Some("api / b_guide.md"));
    wait_until(app, |cx| cx.find("ql.markdown").is_some());
    app.press("right");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("c_dot.png"))
            && cx.find("ql.image").is_some()
    });

    // Step back to b_guide.md with left, j/k and Ctrl+N/P, then Enter to open it in a tab.
    app.press("left");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("b_guide.md"))
    });
    app.press("j");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("c_dot.png"))
    });
    app.press("k");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("b_guide.md"))
    });
    app.press("ctrl-n");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("c_dot.png"))
    });
    app.press("ctrl-p");
    wait_until(app, |cx| {
        label(cx, "ql.path").is_some_and(|p| p.ends_with("b_guide.md"))
    });
    app.press("enter");
    assert!(app.find("ql.peek").is_none());
    wait_until(app, |cx| cx.find("doc.file.b_guide.md").is_some());

    // Space on a diff row in Changes opens Quick Look as a DiffView, with toggle to full file.
    open_tab(app, "tool.Changes");
    wait_until(app, |cx| cx.find(("changes.row", 1usize)).is_some());
    app.click(("changes.row", 1usize));
    app.press("space");
    assert!(app.find("ql.peek").is_some_and(|e| e.visible()));
    let diff_line = |cx: &mut VisualTestContext, wanted| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within("ql.diff")
                .find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(wanted))
        })
    };
    wait_until(app, |cx| {
        cx.find("ql.diff").is_some()
            && diff_line(cx, "pub fn greet() -> &'static str { \"hello\" }")
    });
    assert_eq!(label(app, "ql.toggleMode").as_deref(), Some("Full file"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.code").is_some());
    assert_eq!(label(app, "ql.toggleMode").as_deref(), Some("Show diff"));
    app.click("ql.toggleMode");
    wait_until(app, |cx| cx.find("ql.diff").is_some());
    app.press("escape");
    assert!(app.find("ql.peek").is_none());

    // Space on a commit in Log opens Quick Look on the commit.
    open_tab(app, "bottom.Log");
    wait_until(app, |cx| cx.find(("log.row", 0usize)).is_some());
    app.click(("log.row", 0usize));
    app.press("space");
    assert!(app.find("ql.peek").is_some_and(|e| e.visible()));
    let line = |cx: &mut VisualTestContext, wanted| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.within("ql.commit.diff")
                .find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(wanted))
        })
    };
    wait_until(app, |cx| {
        cx.find("ql.commit.diff").is_some() && line(cx, "pub fn greet() -> &'static str { \"hi\" }")
    });
    app.click(("ql.commit.file", 1usize));
    wait_until(app, |cx| line(cx, "Rendered markdown body."));
    assert_eq!(
        app.find(("ql.commit.file", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("space");
    assert!(app.find("ql.peek").is_none());
}

#[gpui_kit::test]
fn quick_look_hides_full_file_toggle_for_deleted_diff(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        sb.commit_files(&r, "gone", [("gone.rs", "pub fn old() {}\n")]);
        std::fs::remove_file(r.join("gone.rs")).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("sessions.row.main");
    open_tab(app, "tool.Changes");
    wait_until(app, |cx| cx.find(("changes.row", 1usize)).is_some());
    app.click(("changes.row", 1usize));
    app.press("space");
    wait_until(app, |cx| cx.find("ql.diff").is_some());
    assert!(
        app.find("ql.toggleMode").is_none(),
        "deleted file diff must not offer Full file"
    );
}

#[gpui_kit::test]
fn event_popover_anchors_to_ci_failure_and_council_finding(cx: &mut TestAppContext) {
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
    app.click("rail.overview");
    app.click("title.rightRail");

    wait_until(&mut app, |cx| {
        let labels: Vec<String> = (0..6usize)
            .filter_map(|i| label(cx, ("right.event", i)))
            .collect();
        labels.iter().any(|l| l.contains("CI failed"))
            && labels.iter().any(|l| l.contains("Council review of"))
            && labels.iter().any(|l| l.contains("Disk cache rebuilt"))
    });

    let find_event = |cx: &mut VisualTestContext, needle: &str| {
        (0..8usize)
            .find(|&i| label(cx, ("right.event", i)).is_some_and(|l| l.contains(needle)))
            .unwrap()
    };

    // 1. CI failure popover: compressed failures + inline Full log toggle.
    let ci_ix = find_event(&mut app, "CI failed");
    app.click(("right.event", ci_ix));
    assert!(app.find("event.popover").is_some_and(|e| e.visible()));
    wait_until(&mut app, |cx| {
        label(cx, "event.popover.ciCompressed")
            .is_some_and(|s| s.contains("FAILED owner_socket::handoff"))
    });
    assert!(app.find("event.popover.ciFullLog").is_none());
    app.click("event.popover.ciBrowser");
    assert_eq!(
        app.opened_url(),
        Some(format!("{}/group/app/-/jobs/4813", forge.gitlab()))
    );
    app.click("event.popover.fullLog");
    assert!(
        app.find("event.popover.ciFullLog")
            .is_some_and(|e| e.visible())
    );

    // 2. Clicking a log event replaces the popover cleanly (no Back stack) and offers Dismiss.
    let log_ix = find_event(&mut app, "Disk cache rebuilt");
    app.click(("right.event", log_ix));
    assert!(app.find("overlay.back").is_none());
    assert!(app.find("event.popover.copy").is_some());
    assert!(app.find("event.popover.dismiss").is_some());

    // 3. Clicking a council run event closes the popover and opens the council run directly.
    let council_ix = find_event(&mut app, "Council review of");
    app.click(("right.event", council_ix));
    wait_until(&mut app, |cx| {
        cx.find("event.popover").is_none()
            && cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Council { .. })))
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
    assert!(app.find("overlay.toasts").is_some_and(|e| e.visible()));
    assert!(app.find(ready_el.clone()).is_some_and(|e| e.visible()));
    assert!(app.find(fail_el.clone()).is_some_and(|e| e.visible()));

    // Hover pauses the auto-dismiss countdown.
    app.update(|w, cx| w.hover(ready_el.clone(), cx));
    settle(app);
    assert!(app.activity(|a, _| a.is_paused(ready_id)));
    assert!(
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within(ready_el.clone())
                .find("toast.status")
                .label()
                .map(String::from)
        })
        .is_some_and(|status| status.ends_with(" · Paused")),
    );

    // Failures stay sticky (no auto-dismiss timer).
    assert_eq!(app.activity(|a, _| a.remaining(fail_id)), None);
    assert_eq!(
        app.update(|w, cx| {
            w.render_frame(cx);
            w.within(fail_el.clone())
                .find("toast.status")
                .label()
                .map(String::from)
        })
        .as_deref(),
        Some("Stays until dismissed")
    );

    // Primary action runs and dismisses the ready toast; failure stays until dismissed.
    app.update(|w, cx| w.within(ready_el.clone()).click("toast.action", cx));
    settle(app);
    assert!(app.find(ready_el).is_none());
    assert!(app.find(fail_el.clone()).is_some_and(|e| e.visible()));

    app.update(|w, cx| w.within(fail_el.clone()).click("close", cx));
    settle(app);
    assert!(app.find(fail_el).is_none());
}

#[gpui_kit::test]
fn toasts_draw_above_settings_and_overlays_and_actionable_info_logs(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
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

    // Open AskSheet overlay and verify toast still draws and dismisses on top of it.
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo_path, r#"ask Bash {"command":"echo hi"}"#.into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| Waiting::get(cx).entries().count() == 1)
    });
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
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
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
}

#[gpui_kit::test]
fn ask_sheet_counts_and_steps_through_waiting_and_mission_attention(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
        detached_core::chat_settings::Preset::save(&sb.state, |p| {
            p.choices("claude").mode = Some("ask".into());
        })
        .unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let repos = app.workspace(|w, _| w.repos().iter().map(|r| r.path.clone()).collect::<Vec<_>>());
    app.update(|_, cx| {
        chat::ask(
            repos[0].clone(),
            r#"ask Bash {"command":"echo check"}"#.into(),
            cx,
        );
    });
    wait_until(app, |cx| {
        cx.update(|_, cx| Waiting::get(cx).entries().count() == 1)
    });
    app.update(|_, cx| chat::ask(repos[1].clone(), "die".into(), cx));
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repos[1], 0, cx)
                .is_some_and(|c| c.read(cx).state(cx) == chat::State::Failed)
        })
    });

    assert_eq!(label(app, "title.needs").as_deref(), Some("Needs you · 2"));
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 1 of 2")
    );
    assert!(app.find("ask.sheet.next").is_some());

    app.click("ask.sheet.next");
    settle(app);
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 2 of 2")
    );
    assert!(app.find("ask.sheet.command").is_none());

    app.press("left");
    settle(app);
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 1 of 2")
    );
    assert!(app.find("ask.sheet.command").is_some());

    app.press("ctrl-n");
    settle(app);
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 2 of 2")
    );
    app.press("ctrl-p");
    settle(app);
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 1 of 2")
    );
}

#[gpui_kit::test]
fn hud_header_footer_and_toast_hold_bounds_at_130_percent(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
        claude(sb, &detached_core::testutil::claude::fake());
        sb.state.change_text_size(|_| 130).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    let repos = app.workspace(|w, _| w.repos().iter().map(|r| r.path.clone()).collect::<Vec<_>>());
    let main = app.update(|w, cx| {
        shell::start_waiting_alerts(cx);
        for (i, repo) in repos.into_iter().enumerate() {
            chat::ask(
                repo,
                format!("ask Bash {{\"command\":\"echo waiting-{i}\"}}"),
                cx,
            );
        }
        w.window_handle()
    });
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().count() == 2)
    });
    let hud = |app: &mut VisualTestContext| {
        app.update(|_, cx| cx.windows().into_iter().find(|w| *w != main))
    };
    wait_until(app, |app| hud(app).is_some());
    let mut popup = VisualTestContext::from_window(hud(app).unwrap(), cx);
    wait_until(&mut popup, |p| p.find("ask.sheet.next").is_some());

    let hud_vp = popup.update(|w, _| w.viewport_size());
    let close = popup.find("waiting.hud.close").unwrap().bounds();
    let open_btn = popup.find("waiting.hud.open").unwrap().bounds();
    let next = popup.find("ask.sheet.next").unwrap().bounds();
    let allow = popup.find("ask.sheet.allow").unwrap().bounds();
    assert!(
        close.right() <= hud_vp.width + px(0.5),
        "HUD close clipped: {close:?} in {hud_vp:?}"
    );
    assert!(
        open_btn.right() <= close.left() + px(0.5),
        "HUD open overlaps close: {open_btn:?} vs {close:?}"
    );
    assert!(
        (open_btn.center().y - next.center().y).abs() <= px(4.),
        "HUD header items wrapped: {open_btn:?} vs {next:?}"
    );
    assert!(
        allow.right() <= hud_vp.width + px(0.5) && allow.bottom() <= hud_vp.height + px(0.5),
        "HUD Allow once clipped: {allow:?} in {hud_vp:?}"
    );
    popup.click("ask.sheet.allow");
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().count() == 1)
    });
    popup.click("ask.sheet.allow");
    wait_until(app, |app| hud(app).is_none());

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

    // Events toolbar stays single-line and unclipped at narrow width & 130%.
    app.activity(|a, cx| {
        a.record(Level::Error, "err 1", cx);
        a.record(Level::Warn, "warn 1", cx);
    });
    app.simulate_resize(size(px(460.), px(600.)));
    open_tab(app, "bottom.Events");
    wait_until(app, |cx| cx.find("events.toolbar").is_some());
    let bar_all = app.find("events.toolbar").unwrap().bounds();
    app.update(|w, cx| w.within("events.filter").click(2usize, cx));
    settle(app);
    let bar_warn = app.find("events.toolbar").unwrap().bounds();
    let warn_seg = app.update(|w, _| w.within("events.filter").find(2usize).bounds());
    let clear_b = app.find("events.clear").unwrap().bounds();
    assert!(
        (bar_all.size.height - bar_warn.size.height).abs() <= px(0.5),
        "events toolbar wrapped: {bar_all:?} vs {bar_warn:?}"
    );
    assert!(
        warn_seg.right() <= clear_b.left() + px(0.5)
            && clear_b.right() <= bar_warn.right() + px(0.5),
        "events toolbar clipped: warnings={warn_seg:?} clear={clear_b:?} bar={bar_warn:?}"
    );
}

#[gpui_kit::test]
fn overlay_traps_tab_returns_focus_and_back_chord_pops_drilled_popup(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = worktree(sb, "api", "renewal");
        sb.commit(&tree, "work.txt", "done\n", "session work");
        sessions::adopt(&sb.state, &ws, "Renewal", &[tree.display().to_string()]).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.ready.0").is_some());

    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| chat::ask(repo_path, "ask Bash {\"command\":\"echo hi\"}".into(), cx));
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().next().is_some())
    });

    app.click("rail.overview");
    wait_until(app, |app| app.find("overview.ready.0").is_some());
    let trigger_focus = app.update(|w, cx| w.focused(cx));

    // Open MissionPeek and verify Tab stays trapped inside overlay.panel.
    app.press("space");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    for key in ["tab", "tab", "tab", "tab", "tab", "shift-tab", "shift-tab"] {
        app.press(key);
        let (focus, in_overlay) = app.update(|w, cx| {
            (
                w.focused(cx),
                w.context_stack().iter().any(|c| c.contains("Overlay")),
            )
        });
        assert!(focus.is_some(), "{key} must keep focus on a control");
        assert_ne!(focus, trigger_focus, "{key} must not escape open overlay");
        assert!(in_overlay, "{key} must stay inside overlay.panel");
    }

    // Drill into AskSheet on top of MissionPeek; Back chord returns to MissionPeek.
    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_some_and(|e| e.visible()));

    let back_key = if cfg!(target_os = "macos") {
        "secondary-["
    } else {
        "alt-left"
    };
    app.press(back_key);
    assert!(app.find("ask.sheet").is_none());
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_none());

    // Closing via Escape returns focus to the trigger.
    app.press("escape");
    assert!(app.find("mission.peek").is_none());
    assert_eq!(app.update(|w, cx| w.focused(cx)), trigger_focus);
}

#[gpui_kit::test]
fn tab_reaches_buttons_and_f_labels_former_plain_click_targets(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = worktree(sb, "api", "renewal");
        sb.commit(&tree, "work.txt", "done\n", "session work");
        sessions::adopt(&sb.state, &ws, "Renewal", &[tree.display().to_string()]).unwrap();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    wait_until(app, |app| app.find("overview.ready.0").is_some());

    // Tab reaches overlay.close (ui::icon_button) inside an open sheet and Enter activates it
    // without triggering MissionPeek's Enter shortcut (which would leave Overview for the room).
    app.click("overview.ready.0");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    let panel_focus = app.update(|w, cx| w.focused(cx));
    app.press("tab");
    let close_focus = app.update(|w, cx| w.focused(cx));
    assert!(close_focus.is_some());
    assert_ne!(
        close_focus, panel_focus,
        "Tab must advance focus from overlay.panel to overlay.close"
    );
    app.press("enter");
    assert!(
        app.find("mission.peek").is_none(),
        "Enter on focused overlay.close must close the sheet"
    );
    assert!(
        app.find("overview.ready.0").is_some_and(|e| e.visible()),
        "activating overlay.close must stay on Overview rather than opening the session room"
    );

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
fn event_popover_mission_peek_and_toasts_stay_reachable_at_720x480_with_large_text(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = worktree(sb, "api", "renewal");
        sb.commit(&tree, "work.txt", "done\n", "session work");
        sessions::adopt(&sb.state, &ws, "Renewal", &[tree.display().to_string()]).unwrap();
    });

    compact_large_text(app);
    app.activity(|a, cx| a.record(Level::Warn, "Repository hook skipped", cx));
    app.click("rail.overview");
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "panel.rightRail"));
    wait_until(app, |cx| {
        (0..8usize).any(|i| {
            label(cx, ("right.event", i)).is_some_and(|l| l.contains("Repository hook skipped"))
        })
    });
    let idx = (0..8usize)
        .find(|&i| {
            label(app, ("right.event", i)).is_some_and(|l| l.contains("Repository hook skipped"))
        })
        .unwrap();
    app.click(("right.event", idx));
    wait_until(app, |app| app.find("event.popover.openEvents").is_some());
    assert_reachable(app, "event.popover.dismiss");
    assert_reachable(app, "event.popover.copy");
    assert_reachable(app, "event.popover.openEvents");
    app.press("escape");
    wait_until(app, |app| app.find("event.popover").is_none());

    // Mission peek footer buttons wrap and stay reachable.
    wait_until(app, |app| app.find("overview.ready.0").is_some());
    app.click("overview.ready.0");
    wait_until(app, |app| app.find("mission.peek.accept").is_some());
    assert_reachable(app, "mission.peek.openRoom");
    assert_reachable(app, "mission.peek.rework");
    assert_reachable(app, "mission.peek.accept");
    app.press("escape");
    wait_until(app, |app| app.find("mission.peek").is_none());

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
    wait_until(app, |app| app.find("toast.action").is_some());
    assert_reachable(app, "toast.action");
    assert_reachable(app, "overlay.toasts");
}

#[gpui_kit::test]
fn screen_dispatch_order_ctrl_n_beats_mission_new_and_j_types_into_filter(cx: &mut TestAppContext) {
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
    app.activity(|a, cx| {
        a.record(Level::Info, "jump third", cx);
        a.record(Level::Warn, "jump second", cx);
        a.record(Level::Error, "jump first", cx);
    });

    app.press("secondary-8");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert_eq!(
        app.find(("events.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );

    // Ctrl+N moves down inside Screen and must beat global mission.new (Ctrl+N on Linux).
    app.press("ctrl-n");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert_eq!(
        mission_hits.get(),
        0,
        "Ctrl+N in Screen must beat mission.new"
    );
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-p");
    assert_eq!(
        app.find(("events.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );

    // With filter focused, j types into the filter rather than moving selection, while Ctrl+N still moves.
    app.press("/");
    app.press("j");
    assert_eq!(app.find("events.screen.filter").unwrap().value(), Some("j"));
    assert_eq!(
        app.find(("events.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-n");
    assert_eq!(
        mission_hits.get(),
        0,
        "Ctrl+N in Screen filter must beat mission.new"
    );
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );

    // Pressing the opening chord again closes the screen; outside the screen mission.new runs.
    app.press("secondary-8");
    assert!(app.find("events.screen").is_none());
    app.press("secondary-n");
    assert_eq!(mission_hits.get(), 1);
}

#[gpui_kit::test]
fn events_screen_follows_the_popup_screen_key_contract(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("rail.overview");
    let trigger_focus = app.update(|w, cx| w.focused(cx));

    app.activity(|a, cx| {
        a.record(Level::Warn, "xeno warn", cx);
        a.record(Level::Error, "xeno err", cx);
        a.record(Level::Error, "alpha err", cx);
    });

    // Open by chord Mod+8: marks unread events read and avoids duplicate Copy chips.
    assert!(app.activity(|a, _| a.unread) > 0);
    app.press("secondary-8");
    assert_eq!(app.activity(|a, _| a.unread), 0);
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert!(app.find("events.screen.key.c").is_none());
    assert!(
        app.find("events.screen.detail")
            .is_some_and(|e| e.visible())
    );
    assert!(
        app.find("events.screen.footer")
            .is_some_and(|e| e.visible())
    );
    assert_eq!(
        app.find(("events.screen.section", 0usize))
            .unwrap()
            .selected(),
        Some(true)
    );
    assert_eq!(
        app.find(("events.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );

    // j, k, ctrl-n move selection.
    app.press("j");
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("k");
    assert_eq!(
        app.find(("events.screen.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    app.press("ctrl-n");
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );

    // 2 picks the 2nd visible row and runs Enter (copies message).
    app.press("k");
    app.press("2");
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("xeno err")
    );

    // Right arrow drills into the child screen; Left arrow returns via Overlay::back.
    app.press("right");
    assert!(app.find("events.detail").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_some_and(|e| e.visible()));
    app.press("left");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_none());

    // Clicking a section tab switches sections (Errors: 2 rows) and keeps list focus for Enter/Space.
    app.click(("events.screen.section", 1usize));
    assert_eq!(
        app.find(("events.screen.section", 1usize))
            .unwrap()
            .selected(),
        Some(true)
    );
    assert!(app.find(("events.screen.row", 1usize)).is_some());
    assert!(app.find(("events.screen.row", 2usize)).is_none());

    // /x filters; Backspace empties the filter and returns to list mode.
    app.press("/");
    app.press("x");
    assert_eq!(app.find("events.screen.filter").unwrap().value(), Some("x"));
    assert_eq!(
        label(app, ("events.screen.row", 0usize)).as_deref(),
        Some("xeno err")
    );
    assert!(app.find(("events.screen.row", 1usize)).is_none());

    app.press("backspace");
    assert_eq!(app.find("events.screen.filter").unwrap().value(), Some(""));
    assert!(app.find(("events.screen.row", 1usize)).is_some());
    // Back in list mode: j moves selection, Enter copies row 1, Space peeks.
    app.press("j");
    assert_eq!(
        app.find(("events.screen.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("enter");
    assert_eq!(
        app.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("xeno err")
    );

    // Space opens Quick Look peek and closes back to Events.
    app.press("space");
    assert!(app.find("events.peek").is_some_and(|e| e.visible()));
    app.press("space");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));

    // Shift+F10 opens the row's context menu.
    app.press("shift-f10");
    assert!(app.update(|w, cx| ui::menu::pick("Copy message", w, cx)));
    settle(app);

    // x in Errors clears only errors and leaves warnings intact.
    app.press("x");
    assert!(app.find(("events.screen.row", 0usize)).is_none());
    app.press("tab");
    assert_eq!(
        label(app, ("events.screen.row", 0usize)).as_deref(),
        Some("xeno warn")
    );

    // Escape closes the layer and returns focus to the trigger.
    app.press("escape");
    assert!(app.find("events.screen").is_none());
    assert_eq!(app.update(|w, cx| w.focused(cx)), trigger_focus);

    // Leader E opens Events screen and Shift+Enter opens the Events dock tab.
    app.press("secondary-shift-space");
    app.press("e");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    app.press("shift-enter");
    assert!(app.find("events.screen").is_none());
    wait_until(app, |cx| cx.find("events.toolbar").is_some());
}

#[gpui_kit::test]
fn screen_panel_bounds_stay_still_while_filtering(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));
    app.activity(|a, cx| {
        for i in 0..6 {
            a.record(Level::Info, format!("event item {i}"), cx);
        }
    });

    app.press("secondary-8");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert_reachable(app, "events.screen.footer");
    let panel_before = app.find("overlay.panel").unwrap().bounds();
    let screen_before = app.find("events.screen").unwrap().bounds();

    // Typing a printable key directly from list mode starts filtering with zero layout shift.
    app.press("z");
    assert_eq!(app.find("events.screen.filter").unwrap().value(), Some("z"));
    assert!(app.find(("events.screen.row", 0usize)).is_none());
    assert_eq!(app.find("overlay.panel").unwrap().bounds(), panel_before);
    assert_eq!(app.find("events.screen").unwrap().bounds(), screen_before);

    app.press("backspace");
    assert!(app.find(("events.screen.row", 0usize)).is_some());
    assert_eq!(app.find("overlay.panel").unwrap().bounds(), panel_before);
    assert_eq!(app.find("events.screen").unwrap().bounds(), screen_before);
}

#[gpui_kit::test]
fn shortcuts_sheet_opens_on_mod_slash_and_question_mark_and_filters(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.simulate_resize(size(px(1400.), px(900.)));

    app.press("secondary-/");
    assert!(app.find("keymap.sheet").is_some_and(|e| e.visible()));
    assert!(app.find("keymap.sheet.detail").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, ("keymap.sheet.section", 0usize)).as_deref(),
        Some("All")
    );
    assert_eq!(
        label(app, ("keymap.sheet.section", 1usize)).as_deref(),
        Some("Pickers")
    );
    assert_eq!(
        label(app, ("keymap.sheet.section", 2usize)).as_deref(),
        Some("Screens")
    );

    // Filtering narrows the list to matching actions.
    app.press("/");
    app.input("Events");
    assert_eq!(
        label(app, ("keymap.sheet.row", 0usize)).as_deref(),
        Some("Events")
    );

    // Mod+/ toggles the shortcuts sheet closed.
    app.press("secondary-/");
    assert!(app.find("keymap.sheet").is_none());

    // ? from navigation opens the shortcuts sheet, Tab cycles sections, Mod+Enter opens Settings.
    app.press("?");
    assert!(app.find("keymap.sheet").is_some_and(|e| e.visible()));
    app.press("tab");
    assert_eq!(
        app.find(("keymap.sheet.section", 1usize))
            .unwrap()
            .selected(),
        Some(true)
    );
    app.press("secondary-enter");
    assert!(app.find("keymap.sheet").is_none());
    wait_until(app, |app| app.find("settings.keymap").is_some());
}

#[gpui_kit::test]
fn screens_stay_reachable_at_720x480_with_large_text(cx: &mut TestAppContext) {
    let app = &mut open_app(cx);
    app.activity(|a, cx| {
        a.record(Level::Error, "err event", cx);
        a.record(Level::Warn, "warn event", cx);
    });
    compact_large_text(app);

    app.press("secondary-8");
    assert!(app.find("events.screen").is_some_and(|e| e.visible()));
    assert_reachable(app, "events.screen.footer");
    assert_reachable(app, "events.screen.key.enter");
    assert_reachable(app, "events.screen.key.openTab");
    assert_reachable(app, "events.screen.key.x");
    for i in 0..3usize {
        assert_reachable(app, ("events.screen.section", i));
    }
    app.press("escape");
    assert!(app.find("events.screen").is_none());

    app.press("secondary-/");
    assert!(app.find("keymap.sheet").is_some_and(|e| e.visible()));
    assert_reachable(app, "keymap.sheet.footer");
    assert_reachable(app, "keymap.sheet.key.primary");
    for i in 0..6usize {
        assert_reachable(app, ("keymap.sheet.section", i));
    }
    app.press("escape");
    assert!(app.find("keymap.sheet").is_none());
}

#[gpui_kit::test]
fn passive_toast_omits_footer_and_exposes_status_in_description_and_tooltip(
    cx: &mut TestAppContext,
) {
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
    assert!(
        app.find("toast.status").is_none(),
        "passive toast without action must omit footer"
    );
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
            .filter(|t| t.visible() && t.path().contains(&"tooltip-popup".into()))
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
    let status = label(app, "toast.status").expect("actionable toast status");
    assert!(!status.contains("Hover to pause"), "{status}");
    let action_h = app.find(action_el).unwrap().bounds().size.height;
    assert!(
        action_h > passive_h,
        "passive toast ({passive_h:?}) should be shorter than actionable ({action_h:?})"
    );
}

#[gpui_kit::test]
fn ask_sheet_drops_duplicate_labels_and_mission_peek_uses_compact_repo_table(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "compact");
        write(
            &api,
            [("alpha.rs", "fn a() {}\n"), ("beta.rs", "fn b() {}\n")],
        );
        sessions::adopt(&sb.state, &ws, "Compact", &[api.display().to_string()]).unwrap();
        claude(sb, &detached_core::testutil::claude::fake());
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo_path = app.workspace(|w, _| w.repos()[0].path.clone());
    app.update(|_, cx| {
        chat::ask(
            repo_path,
            r#"ask Bash {"command":"echo compact"}"#.into(),
            cx,
        )
    });
    wait_until(app, |app| {
        app.update(|_, cx| Waiting::get(cx).entries().count() == 1)
    });

    app.press("secondary-j");
    assert!(app.find("ask.sheet").is_some_and(|e| e.visible()));
    assert_eq!(
        label(app, "ask.sheet.kicker").as_deref(),
        Some("Needs you · 1 of 1")
    );
    let header_left = app.find("ask.sheet.headerLeft").unwrap().bounds();
    let kicker = app.find("ask.sheet.kicker").unwrap().bounds();
    assert!(
        (header_left.right() - kicker.right()).abs() <= px(1.),
        "header should not include a duplicate wait-type tag after kicker: header_left={header_left:?} kicker={kicker:?}"
    );
    assert!(
        label(app, "ask.sheet.card")
            .as_deref()
            .is_some_and(|l| l.starts_with("Permission requested · "))
    );
    let card = app.find("ask.sheet.card").unwrap().bounds();
    let command = app.find("ask.sheet.command").unwrap().bounds();
    assert!(
        command.top() - card.top() < px(74.),
        "command box should sit directly below meta without extra section label: {:?}",
        command.top() - card.top()
    );
    app.press("a");
    wait_until(app, |app| app.find("ask.sheet").is_none());

    app.click("rail.overview");
    wait_until(app, |app| app.find("overview.working.0").is_some());
    app.click("overview.working.0");
    assert!(app.find("mission.peek").is_some_and(|e| e.visible()));
    wait_until(app, |app| app.find(("mission.peek.repo", 0usize)).is_some());

    let row = app.find(("mission.peek.repo", 0usize)).unwrap();
    assert_eq!(row.role(), Some(gpui_kit::Role::Button));
    assert!(
        row.bounds().size.height <= px(32.),
        "repo table row should be 1 line: {:?}",
        row.bounds().size.height
    );
    assert!(app.find(("mission.peek.repo.files", 0usize)).is_none());

    app.update(|w, cx| w.hover(("mission.peek.repo", 0usize), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(texts(w).iter().any(|t| {
            t.visible()
                && t.path().contains(&"tooltip-popup".into())
                && t.text().contains("alpha.rs")
                && t.text().contains("beta.rs")
        }));
    });

    app.click(("mission.peek.repo", 0usize));
    wait_until(app, |app| {
        app.find(("mission.peek.repo.files", 0usize)).is_some()
    });
    let files = label(app, ("mission.peek.repo.files", 0usize)).unwrap();
    assert!(files.contains("alpha.rs") && files.contains("beta.rs"));

    app.click(("mission.peek.repo", 0usize));
    assert!(app.find(("mission.peek.repo.files", 0usize)).is_none());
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
    assert_eq!(label(app, "toast.status").as_deref(), Some("4s"));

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
    assert_eq!(label(app, "toast.status").as_deref(), Some("3s"));

    app.executor().advance_clock(Duration::from_secs(3));
    settle(app);
    assert_eq!(activity_hits.get(), 1);
    assert!(app.find(el).is_none());
}
