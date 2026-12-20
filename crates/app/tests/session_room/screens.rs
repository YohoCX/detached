//! Session room screens, lenses, diff notes, CI, and processes tests.

use super::*;

fn painted_exact(cx: &mut VisualTestContext, text: &str) -> bool {
    cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::texts(w)
            .into_iter()
            .any(|t| t.visible() && t.text() == text)
    })
}

fn assert_hover_tip(app: &mut VisualTestContext, id: impl Into<ElementId>, needle: &str) {
    app.update(|w, cx| w.hover(id, cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            texts(w).iter().any(|t| {
                t.visible()
                    && t.path().contains(&"tooltip-popup".into())
                    && t.text().contains(needle)
            }),
            "missing tooltip containing {needle:?}"
        );
    });
}

#[gpui_kit::test]
fn diff_notes_batch_across_checkouts_and_resend_only_unresolved_notes(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut base = String::new();
    let mut paths = Vec::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        base = sb.git(&api, &["rev-parse", "HEAD"]);
        sb.commit(&api, "README.md", "api changed\n", "Change greeting");
        write(&web, [("web.txt", "web added\n")]);
        paths = [api, web]
            .map(|p| p.to_string_lossy().into_owned())
            .to_vec();
        claude(sb, &detached_core::testutil::claude::fake());
        session_id = sessions::adopt(&sb.state, &ws, "Review", &paths)
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    wait_until(app, |cx| {
        find_row(cx, "README.md").is_some() && find_row(cx, "web.txt").is_some()
    });
    let api_row = find_row(app, "README.md").unwrap();
    app.click(api_row);
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    wait_until(app, |cx| has_line(cx, "hello"));
    app.update(|w, cx| w.within(("old", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Keep the old greeting.");
    app.click("room.notes.save");
    assert_eq!(
        label(app, "room.note.body").as_deref(),
        Some("Keep the old greeting.")
    );
    let card = app.find("room.note.card").unwrap().bounds();
    let resolve = app.find("room.note.resolve").unwrap().bounds();
    assert!(resolve.right() <= card.right());
    assert!(label(app, "room.notes.place").is_some_and(|place| place.contains("/README.md")));

    app.update(|w, cx| w.within("diff.mode").click(1usize, cx));
    let web_row = find_row(app, "web.txt").unwrap();
    app.click(web_row);
    wait_until(app, |cx| has_line(cx, "web added"));
    app.update(|w, cx| w.within(("new", 0usize)).hover("source", cx));
    wait_until(app, |cx| cx.find("diff.add").is_some());
    app.click("diff.add");
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Explain the web change.");
    app.click("room.notes.save");
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("2 Diff Notes queued")
    );
    assert_eq!(
        label(app, "room.notes.send").as_deref(),
        Some("Send 2 notes to conductor →")
    );
    write(&PathBuf::from(&paths[1]), [("web.txt", "web revised\n")]);
    app.update(|_, cx| kernel::invalidate::status(cx, &paths[1]).detach());
    wait_until(app, |cx| has_line(cx, "web revised"));
    assert!(app.find("room.note.body").is_none());

    app.click("room.notes.choose");
    wait_until(app, |cx| cx.find(("menu.item", 0usize)).is_some());
    app.click(("menu.item", 0usize));
    assert_eq!(
        app.workspace(|w, _| w.shown().cloned()),
        Some(Doc::SessionOverview)
    );
    assert_eq!(
        label(app, "room.notes.send").as_deref(),
        Some("Create chat and send 2 notes")
    );
    app.click("room.notes.send");
    let Some(Doc::Chat { repo, n }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected a new session chat");
    };
    assert_eq!(
        sessions::chat_owner(&app.sb.state, &repo).unwrap().1,
        session_id
    );
    let prompts = |app: &mut VisualTestContext| {
        app.update(|_, cx| {
            chat::find(&repo, n, cx)
                .unwrap()
                .read(cx)
                .feed(cx)
                .filter_map(|(_, item)| match item {
                    Item::User(text) => Some(text.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    wait_until(app, |cx| prompts(cx).len() == 1);
    let first = &prompts(app)[0];
    assert!(
        first.contains(&format!("{:?}", paths[0])) && first.contains(&format!("{:?}", paths[1])),
        "{first}"
    );
    assert!(
        first.contains(&format!("\"README.md\":1 ({base})")),
        "{first}"
    );
    assert!(first.contains("Reviewed line: \"hello\""), "{first}");
    assert!(first.contains("\"web.txt\":1 (working tree)"), "{first}");
    assert!(first.contains("Reviewed line: \"web added\""), "{first}");
    assert!(first.contains("Keep the old greeting.") && first.contains("Explain the web change."));

    app.click("doc.session-overview");
    app.press("secondary-3");
    wait_until(app, |cx| cx.find("room.notes.toggle").is_some());
    app.click("room.notes.toggle");
    wait_until(app, |cx| cx.find(("room.notes.row", 0usize)).is_some());
    app.update(|w, cx| w.hover(("room.notes.row", 0usize), cx));
    settle(app);
    app.update(|w, cx| {
        w.within(("room.notes.row", 0usize))
            .click("room.note.resolve", cx);
    });
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("1 Diff Note queued")
    );
    app.click("room.notes.choose");
    wait_until(app, |cx| cx.find(("menu.item", 1usize)).is_some());
    app.click(("menu.item", 1usize));
    assert_eq!(prompts(app).len(), 1);
    app.press("secondary-enter");
    wait_until(app, |cx| prompts(cx).len() == 2);
    assert!(app.find("room.changes").is_none());
    let second = &prompts(app)[1];
    assert!(second.contains("Explain the web change."));
    assert!(!second.contains("Keep the old greeting."));
}

#[gpui_kit::test]
fn room_screens_open_by_chords_leader_and_count_chips_and_switch_without_back(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("notes.md", "# Plan\n\nDetails.\n")]);
        write(&web, [("web.txt", "changed\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
        processes::save(
            &sb.state,
            &api,
            &Definition {
                name: "serve".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        api_path = api.display().to_string();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Checkout",
            &[api_path.clone(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));

    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    assert!(app.find("room.lenses").is_none());
    assert!(app.find("room.rightCol").is_none());
    assert!(
        app.find("overview.repositories")
            .is_some_and(|e| e.visible())
    );
    wait_until(app, |cx| {
        cx.find("room.chip.changes").is_some_and(|e| {
            e.label().is_some_and(|l| l.contains("2 changed"))
                && e.description().is_some_and(|d| d.contains('3'))
        })
    });
    assert!(
        app.find("room.chip.preview")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('4'))
    );
    assert!(
        app.find("room.chip.council")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('5'))
    );
    assert!(
        app.find("room.chip.ci")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('I'))
    );
    assert!(
        app.find("room.chip.processes")
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|d| d.contains('6'))
    );
    // Without inline chord badges, all 5 room chips fit on one row at a narrow width where inline
    // chords would wrap, while hover tooltips still carry the chord.
    app.simulate_resize(size(px(500.), px(900.)));
    let chip_y = app.find("room.chip.changes").unwrap().bounds().center().y;
    for chip in [
        "room.chip.preview",
        "room.chip.council",
        "room.chip.ci",
        "room.chip.processes",
    ] {
        assert_eq!(
            app.find(chip).unwrap().bounds().center().y,
            chip_y,
            "{chip}"
        );
    }
    app.simulate_resize(size(px(1400.), px(900.)));
    let changes_chord = app.update(|_, cx| detached_app::keymap::chord_for("panel.changes", cx));
    assert!(!changes_chord.is_empty());
    app.update(|w, cx| w.hover("room.chip.changes", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_secs(1));
    settle(app);
    assert!(
        app.update(|w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w).into_iter().any(|t| {
                t.visible()
                    && t.path().contains(&"tooltip-popup".into())
                    && t.text().contains("2 changed")
                    && t.text().contains(&changes_chord)
            })
        }),
        "room.chip.changes tooltip carries the chord"
    );

    // Each count chip opens its corresponding screen.
    for (chip, screen_id) in [
        ("room.chip.changes", "room.changes"),
        ("room.chip.preview", "room.preview"),
        ("room.chip.council", "room.council"),
        ("room.chip.ci", "room.ci"),
        ("room.chip.processes", "room.processes"),
    ] {
        app.click(chip);
        assert!(
            app.find(screen_id).is_some_and(|e| e.visible()),
            "{chip} must open {screen_id}"
        );
        app.press("escape");
        assert!(app.find(screen_id).is_none());
    }

    // Mod+3 opens Changes; j moves to the second file; Enter opens the diff tab.
    app.press("secondary-3");
    wait_until(app, |cx| {
        cx.find("room.changes").is_some()
            && cx.find(("room.changes.row", 1usize)).is_some()
            && cx.find("room.changes.diff").is_some()
    });
    assert_eq!(
        app.find(("room.changes.row", 0usize)).unwrap().selected(),
        Some(true)
    );
    let second_file = label(app, ("room.changes.row", 1usize)).unwrap();
    app.press("j");
    assert_eq!(
        app.find(("room.changes.row", 1usize)).unwrap().selected(),
        Some(true)
    );
    app.press("enter");
    assert!(app.find("room.changes").is_none());
    let expected_tab = SharedString::from(format!("doc.diff.{second_file}"));
    wait_until(app, |cx| cx.find(expected_tab.clone()).is_some());

    // Inside Changes, Mod+5 replaces with Council and Mod+I replaces with CI, with no Back.
    app.click("doc.session-overview");
    app.press("secondary-3");
    wait_until(app, |cx| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source").into_iter().any(|e| {
                e.label()
                    .is_some_and(|l| l.contains("Plan") || l.contains("changed"))
            })
        })
    });
    app.press("secondary-5");
    assert!(app.find("room.changes").is_none());
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    assert!(
        app.find("overlay.back").is_none(),
        "switching room siblings must not push Back history"
    );

    app.press("secondary-i");
    assert!(app.find("room.council").is_none());
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));
    assert!(app.find("overlay.back").is_none());

    // Mod+4 switches to Preview with no Back; Shift+Enter opens the source file.
    app.press("secondary-4");
    assert!(app.find("room.ci").is_none());
    assert!(app.find("overlay.back").is_none());
    wait_until(app, |cx| cx.find("room.preview.markdown").is_some());
    app.press("shift-enter");
    assert!(app.find("room.preview").is_none());
    wait_until(app, |cx| cx.find("doc.file.notes.md").is_some());

    // Mod+6 opens Processes & Files; s starts and stops the process; l opens its log.
    app.click("doc.session-overview");
    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("serve")
    });
    app.press("s");
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| p.read(cx).running()))
    });
    assert!(label(app, "room.chip.processes").is_some_and(|l| l.contains("1 running")));
    app.press("s");
    wait_until(app, |cx| {
        cx.update(|_, cx| proc::get(cx, &api_path, "serve").is_some_and(|p| !p.read(cx).running()))
    });
    app.press("tab");
    wait_until(app, |cx| cx.find(("room.processes.row", 0usize)).is_some());
    assert!(app.find("room.processes.key.s").is_none());
    assert!(app.find("room.processes.key.l").is_none());
    app.press("l");
    assert!(app.find("room.processes").is_some());
    assert_eq!(
        app.update(|w, _| w.find("room.processes.filter").value().map(str::to_string)),
        Some("l".into())
    );
    app.press("backspace");
    app.press("s");
    assert_eq!(
        app.update(|w, _| w.find("room.processes.filter").value().map(str::to_string)),
        Some("s".into())
    );
    app.press("backspace");
    app.press("shift-tab");
    assert!(app.find("room.processes.key.s").is_some());
    assert!(app.find("room.processes.key.l").is_some());
    app.press("l");
    assert!(app.find("room.processes").is_none());
    let proc_tab = SharedString::from(format!("doc.process.{api_path}"));
    wait_until(app, |cx| cx.find(proc_tab.clone()).is_some());

    // Leader chords C, V, K, I, X open each room screen.
    app.click("doc.session-overview");
    for (letter, screen_id) in [
        ("c", "room.changes"),
        ("v", "room.preview"),
        ("k", "room.council"),
        ("i", "room.ci"),
        ("x", "room.processes"),
    ] {
        app.press("secondary-shift-space");
        app.press(letter);
        assert!(
            app.find(screen_id).is_some_and(|e| e.visible()),
            "Leader {letter} must open {screen_id}"
        );
    }
    app.press("escape");
    assert!(app.find("room.processes").is_none());
}

#[gpui_kit::test]
fn changes_screen_draft_keeps_editor_keys_restores_focus_and_clears_empty_detail(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("a.txt", "alpha\n"), ("b.txt", "beta\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
        api_path = api.display().to_string();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "DraftKeys",
            &[api_path.clone(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let has_alpha = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some("alpha"))
        })
    };
    wait_until(app, |cx| {
        cx.find(("room.changes.row", 1usize)).is_some()
            && cx.find("room.changes.diff").is_some()
            && has_alpha(cx)
    });

    // Empty section clears the stale diff; returning to All restores it.
    app.click(("room.changes.section", 2usize));
    wait_until(app, |cx| cx.find("room.changes.diff").is_none());
    assert!(app.find("overview.changeNote").is_some());
    app.click(("room.changes.section", 0usize));
    wait_until(app, |cx| cx.find("room.changes.diff").is_some());

    // Open a diff note draft and verify shift-enter stays out of screen OpenTab.
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Check alpha");
    app.press("shift-enter");
    assert!(app.find("room.changes").is_some());
    assert!(app.find("room.notes.input").is_some());
    assert!(app.find("doc.changes").is_none());
    assert_eq!(
        app.find(("room.changes.row", 0usize)).unwrap().selected(),
        Some(true)
    );

    // Mod+Enter saves the note and restores focus so a second Mod+Enter sends immediately.
    app.press("secondary-enter");
    wait_until(app, |cx| cx.find("room.notes.input").is_none());
    assert_eq!(
        label(app, "room.notes.toggle").as_deref(),
        Some("1 Diff Note queued")
    );
    app.press("secondary-enter");
    wait_until(app, |cx| cx.find("room.changes").is_none());
    let Some(Doc::Chat { repo, n }) = app.workspace(|w, _| w.shown().cloned()) else {
        panic!("Expected session chat after second Mod+Enter");
    };
    wait_until(app, |cx| {
        cx.update(|_, cx| {
            chat::find(&repo, n, cx).is_some_and(|c| {
                c.read(cx)
                    .feed(cx)
                    .any(|(_, item)| matches!(item, Item::User(t) if t.contains("Check alpha")))
            })
        })
    });

    // Tab in the note draft does not switch sections; Cancel restores focus so Escape closes.
    app.click("doc.session-overview");
    app.press("secondary-3");
    wait_until(app, has_alpha);
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Second note");
    app.press("tab");
    assert_eq!(
        app.find(("room.changes.section", 0usize))
            .unwrap()
            .selected(),
        Some(true)
    );
    app.click("room.notes.cancel");
    wait_until(app, |cx| cx.find("room.notes.input").is_none());
    app.press("escape");
    assert!(app.find("room.changes").is_none());
}

// Fails on Windows CI: see TECHDEBT.
#[cfg(unix)]
#[gpui_kit::test]
fn changes_lens_follows_worktree_edits_without_a_fetch(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        api = worktree(sb, "api", "topic");
        session_id = sessions::adopt(&sb.state, &ws, "Edits", &[api.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.update(|_, cx| kernel::invalidate::watch(cx));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    wait_watched(app, |cx| {
        cx.update(|_, cx| kernel::invalidate::watching(cx))
    });
    wait_until(app, |cx| {
        label(cx, "overview.changeNote").as_deref() == Some("No changes")
    });
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    std::fs::write(api.join("edit.txt"), "first edit\n").unwrap();
    wait_watched(app, |cx| {
        label(cx, ("room.changes.row", 0usize)).as_deref() == Some("edit.txt")
    });
    wait_watched(app, |cx| has_line(cx, "first edit"));
    std::fs::write(api.join("edit.txt"), "second edit\n").unwrap();
    wait_watched(app, |cx| has_line(cx, "second edit"));
}

#[gpui_kit::test]
fn changes_lens_lists_committed_files_and_keeps_a_diff_note_inline(cx: &mut TestAppContext) {
    use detached_core::types::{DiffSide, Side};
    use kernel::diff_notes::{Anchor, Review};
    use kernel::doc::DiffDoc;

    let mut tree = PathBuf::new();
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        tree = worktree(sb, "api", "topic");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::adopt(&sb.state, &ws, "Review", &[tree.display().to_string()])
            .unwrap()
            .id;
        sb.commit(&tree, "committed.txt", "committed line\n", "topic work");
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    let repo = tree.display().to_string();
    app.update(|_, cx| {
        let workspace = kernel::workspace::Workspace::get(cx).id().unwrap();
        Review::new(workspace, &session).save(
            Anchor {
                doc: DiffDoc {
                    repo: repo.clone(),
                    path: "committed.txt".into(),
                    orig_path: None,
                    left: Side::Head,
                    right: Side::Worktree,
                },
                side: DiffSide::New,
                line: 1,
                source: "committed line".into(),
            },
            "A note saved before commit",
            cx,
        );
    });
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    wait_until(app, |app| {
        find_row(app, "committed.txt").is_some()
            && label(app, "room.note.body").as_deref() == Some("A note saved before commit")
    });
    assert!(app.find("overview.changeNote").is_none());
    let lines = SharedString::from(format!("overview.lines.{repo}/committed.txt"));
    wait_until(app, |app| {
        label(app, lines.clone()).as_deref() == Some("1 addition, 0 deletions")
    });

    write(&tree, [("untracked.txt", "local line\n")]);
    app.update(|_, cx| kernel::invalidate::status(cx, &repo).detach());
    wait_until(app, |app| find_row(app, "untracked.txt").is_some());
    assert!(find_row(app, "committed.txt").is_some());
}

#[gpui_kit::test]
fn room_screens_work_on_main_checkouts_for_the_focused_repo(cx: &mut TestAppContext) {
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let a = repo(sb, "api");
        let w = repo(sb, "web");
        write(&a, [("api.txt", "api dirty\n"), ("api.md", "# API\n")]);
        write(&w, [("web.txt", "web dirty\n"), ("web.md", "# Web\n")]);
        processes::save(
            &sb.state,
            &a,
            &Definition {
                name: "api-dev".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        processes::save(
            &sb.state,
            &w,
            &Definition {
                name: "web-dev".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        api = detached_core::os::canonical(&a)
            .unwrap()
            .display()
            .to_string();
        web = detached_core::os::canonical(&w)
            .unwrap()
            .display()
            .to_string();
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click("sessions.row.main");
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.press("secondary-3");
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.changes.row", i)).as_deref() == Some("api.txt"))
    });
    assert!(
        (0usize..4).all(|i| label(app, ("room.changes.row", i)).as_deref() != Some("web.txt")),
        "Main checkouts Changes screen must scope to the focused repo"
    );

    app.press("secondary-4");
    wait_until(app, |cx| {
        label(cx, ("room.preview.row", 0usize)).as_deref() == Some("api.md")
    });

    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("api-dev")
    });
    app.press("escape");

    // Switching the focused repo updates what Main checkouts room screens show.
    app.workspace(|w, cx| w.set_current(Some(web), cx));
    settle(app);
    app.press("secondary-3");
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.changes.row", i)).as_deref() == Some("web.txt"))
    });
    assert!((0usize..4).all(|i| label(app, ("room.changes.row", i)).as_deref() != Some("api.txt")));
    app.press("secondary-6");
    wait_until(app, |cx| {
        label(cx, ("room.processes.row", 0usize)).as_deref() == Some("web-dev")
    });
    app.press("escape");
}

#[gpui_kit::test]
fn changes_screen_arrows_keep_the_selected_file_in_view(cx: &mut TestAppContext) {
    let mut tree = PathBuf::new();
    let mut session = String::new();
    let app = &mut open_app_with(cx, |sb| {
        tree = worktree(sb, "api", "topic");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session = sessions::adopt(&sb.state, &ws, "Many", &[tree.display().to_string()])
            .unwrap()
            .id;
        write(&tree, (0..30).map(|i| (format!("f{i:02}.txt"), "line\n")));
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.press("secondary-3");
    wait_until(app, |app| app.find(("room.changes.row", 0usize)).is_some());
    for _ in 0..29 {
        app.press("down");
    }
    wait_until(app, |app| {
        app.find(("room.changes.row", 29usize))
            .is_some_and(|e| e.selected() == Some(true) && e.visible())
    });
    for _ in 0..29 {
        app.press("up");
    }
    wait_until(app, |app| {
        app.find(("room.changes.row", 0usize))
            .is_some_and(|e| e.selected() == Some(true) && e.visible())
    });
}

#[gpui_kit::test]
fn session_room_change_rows_share_the_context_menu(cx: &mut TestAppContext) {
    let mut session = String::new();
    let mut tree = std::path::PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        tree = worktree(sb, "api", "ctx");
        sb.commit_files(&tree, "add item", [("src/item.rs", "fn a() {}\n")]);
        write(&tree, [("src/item.rs", "fn b() {}\n")]);
        session = sessions::adopt(&sb.state, &ws, "Ctx", &[tree.display().to_string()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session}")));
    app.press("secondary-3");
    wait_until(app, |app| app.find(("room.changes.row", 0usize)).is_some());
    app.update(|w, cx| w.right_click(("room.changes.row", 0usize), cx));
    assert!(app.update(|w, cx| ui::menu::pick("Copy Relative Path", w, cx)));
    assert_eq!(
        app.read_from_clipboard()
            .and_then(|c| c.text().map(|s| s.to_string()))
            .as_deref(),
        Some("src/item.rs")
    );
    app.press("shift-f10");
    assert!(app.update(|w, cx| ui::menu::pick("Show Diff", w, cx)));
    wait_until(app, |app| app.find("doc.diff.src/item.rs").is_some());
}

#[gpui_kit::test]
fn session_room_ci_uses_shared_repo_picker_and_does_not_steal_pipeline_run(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let mut wts = Vec::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, _| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (dir, wt_name) in [("forge/gitlab", "api-wt"), ("forge/github", "web-wt")] {
            let repo = sb.path(dir);
            sb.git(&repo, &["switch", "-q", "--detach", "HEAD"]);
            let wt = sb.path(wt_name);
            sb.git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    &wt.display().to_string(),
                    "feature",
                ],
            );
            wts.push(
                detached_core::os::canonical(&wt)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
        session_id = sessions::adopt(&sb.state, &ws, "CI Room", &wts).unwrap().id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| {
        cx.find("room.chip.council").is_some() && cx.find("room.chip.ci").is_some()
    });
    let api = wts[0].clone();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    // Mod+I opens CI; both session repos appear grouped with their pipelines; Enter opens a job log.
    app.press("secondary-i");
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));
    wait_until(app, |cx| {
        (0usize..8).any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#100")))
            && (0usize..8)
                .any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#200")))
    });
    wait_until(app, |cx| {
        cx.find(("room.ci.job", 101u64)).is_some() || cx.find(("room.ci.job", 201u64)).is_some()
    });
    app.press("enter");
    assert!(app.find("room.ci").is_none());
    wait_until(app, |cx| {
        cx.workspace(|w, _| matches!(w.shown(), Some(Doc::Job { .. })))
    });

    // Mod+5 opens Council; r opens Council tab even with zero open findings.
    app.press("secondary-5");
    assert!(app.find("room.council").is_some_and(|e| e.visible()));
    app.press("r");
    assert!(app.find("room.council").is_none());
    wait_until(app, |cx| on_screen(cx, "tab.council"));

    // Dispatching `pipeline.run` opens the dock Pipelines tab with the run form.
    assert!(app.update(|w, cx| detached_app::actions::run(w, cx, "pipeline.run")));
    settle(app);
    assert!(on_screen(app, "bottom.Pipelines"));
    wait_until(app, |cx| {
        cx.find("run.branch")
            .and_then(|e| e.value().map(String::from))
            .as_deref()
            == Some("feature")
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn session_room_create_mr_targets_row_repo_without_changing_current(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut wts = Vec::new();
    let (mut app, forge, _seed) = open_forge_setup(cx, |sb, _, _| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        for (dir, wt_name, branch) in [
            ("forge/gitlab", "api-wt", "feature"),
            ("forge/github", "web-wt", "topic"),
        ] {
            let repo = sb.path(dir);
            if branch == "topic" {
                sb.git(&repo, &["switch", "-qc", "topic"]);
                sb.commit_files(&repo, "web topic", [("topic.txt", "web\n")]);
                sb.git(&repo, &["update-ref", "refs/remotes/origin/topic", "HEAD"]);
                sb.git(
                    &repo,
                    &["branch", "-q", "--set-upstream-to", "origin/topic"],
                );
            }
            sb.git(&repo, &["switch", "-q", "--detach", "HEAD"]);
            let wt = sb.path(wt_name);
            sb.git(
                &repo,
                &["worktree", "add", "-q", &wt.display().to_string(), branch],
            );
            wts.push(
                detached_core::os::canonical(&wt)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
        session_id = sessions::adopt(&sb.state, &ws, "MR Room", &wts).unwrap().id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("overview.repositories").is_some());
    let api = wts[0].clone();
    let web = wts[1].clone();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let web_idx = app.workspace(|w, _| {
        w.session_repos()
            .iter()
            .position(|r| r.path == web)
            .unwrap()
    });
    assert!(app.find(("overview.repo.createMr", web_idx)).is_none());

    // Creating an MR for web does not mutate Workspace::current().
    let web_target = web.clone();
    app.update(|w, cx| detached_app::forge::create_mr_for(web_target, w, cx));
    wait_until(app, |cx| {
        label(cx, "mr.from").as_deref() == Some("owner/app:topic into owner/app")
            && ready(cx, "mr.submit")
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    app.click("mr.submit");
    let web_mr = SharedString::from(format!("doc.mr.{web}.2"));
    wait_until(app, |cx| cx.find(web_mr.clone()).is_some());
    assert!(
        forge
            .writes()
            .iter()
            .any(|w| w.method == "POST" && w.path == "/ghe/api/v3/repos/owner/app/pulls"),
        "{:?}",
        forge.writes()
    );
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn session_room_changes_base_and_processes_lens_follow_repo_picker(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api = String::new();
    let mut web = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api_wt = worktree(sb, "api", "topic");
        std::fs::write(api_wt.join("api.txt"), "api edit\n").unwrap();
        processes::save(
            &sb.state,
            &api_wt,
            &Definition {
                name: "api-proc".into(),
                command: "echo api".into(),
                ..Default::default()
            },
        )
        .unwrap();

        let web_main = repo(sb, "web");
        sb.git(&web_main, &["switch", "-qc", "release"]);
        sb.commit(&web_main, "rel.txt", "release\n", "release base");
        let rel_sha = sb.git(&web_main, &["rev-parse", "HEAD"]);
        sb.git(
            &web_main,
            &["update-ref", "refs/remotes/origin/release", &rel_sha],
        );
        let store = detached_core::store::RepoStore::open(&sb.state, &web_main).unwrap();
        let files: detached_core::store::Files =
            [(PathBuf::new(), b"base = \"release\"\n".to_vec())].into();
        store
            .write(
                &sb.state,
                detached_core::store::Kind::Recipes,
                detached_core::git::worktree::RECIPE,
                &files,
            )
            .unwrap();
        let web_tree = sb.path("web-topic");
        sb.git(
            &web_main,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &web_tree.display().to_string(),
            ],
        );
        let web_wt = detached_core::os::canonical(&web_tree).unwrap();
        std::fs::write(web_wt.join("web.txt"), "web edit\n").unwrap();
        processes::save(
            &sb.state,
            &web_wt,
            &Definition {
                name: "web-proc".into(),
                command: "echo web".into(),
                ..Default::default()
            },
        )
        .unwrap();

        api = api_wt.display().to_string();
        web = web_wt.display().to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Multi", &[api.clone(), web.clone()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    app.press("secondary-3");
    let pick_section = |app: &mut VisualTestContext, name: &str| {
        let sec = (0usize..6)
            .map(|i| ("room.changes.section", i))
            .find(|&id| label(app, id).as_deref() == Some(name))
            .expect("repo section tab");
        app.click(sec);
    };

    wait_until(app, |cx| {
        label(cx, "room.base").as_deref() == Some("origin/HEAD → worktree")
    });
    pick_section(app, "web");
    wait_until(app, |cx| {
        label(cx, ("room.changes.row", 0usize)).as_deref() == Some("web.txt")
            && label(cx, "room.base").is_some_and(|b| b.contains("release"))
    });
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api.clone())
    );

    // Mod+6 replaces Changes with Processes & Files (no Back) and lists both repos' processes.
    app.press("secondary-6");
    assert!(app.find("overlay.back").is_none());
    wait_until(app, |cx| {
        (0usize..4).any(|i| label(cx, ("room.processes.row", i)).as_deref() == Some("api-proc"))
            && (0usize..4)
                .any(|i| label(cx, ("room.processes.row", i)).as_deref() == Some("web-proc"))
    });
    let web_row = (0usize..4)
        .map(|i| ("room.processes.row", i))
        .find(|&id| label(app, id).as_deref() == Some("web-proc"))
        .unwrap();
    app.click(web_row);
    app.press("shift-enter");
    let web_tab = SharedString::from(format!("doc.process.{web}"));
    wait_until(app, |cx| cx.find(web_tab.clone()).is_some());
    assert_eq!(
        app.workspace(|w, _| w.current().map(String::from)),
        Some(api)
    );
}

#[gpui_kit::test]
fn ci_screen_groups_by_repo_collapses_and_hides_non_main_refs_until_show_all(
    cx: &mut TestAppContext,
) {
    use detached_forge_fake::{Job, Pipeline, Status};

    let mut session_id = String::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, seed| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let make_pipe = |id: u64, r#ref: &str, sha: &str| Pipeline {
            id,
            r#ref: r#ref.into(),
            sha: sha.into(),
            status: Status::Success,
            jobs: vec![Job {
                id: id * 10 + 1,
                name: "build".into(),
                stage: "build".into(),
                status: Status::Success,
                log: "ok\n".into(),
            }],
            source: None,
        };
        let gl_sha = seed.projects[0].pipelines[0].sha.clone();
        seed.projects[0].pipelines = vec![
            make_pipe(105, "other-branch", "deadbeef"),
            make_pipe(104, "refs/merge-requests/99/head", "deadbeef"),
            make_pipe(103, "refs/merge-requests/1/head", &gl_sha),
            make_pipe(102, "dev", "cafebabe"),
            make_pipe(101, "main", "11111111"),
            make_pipe(100, "feature", &gl_sha),
            make_pipe(91, "main", "00000000"),
        ];
        seed.projects[1].default_branch = "trunk".into();
        seed.projects[1].pipelines = vec![
            make_pipe(202, "random-topic", "deadbeef"),
            make_pipe(201, "trunk", "22222222"),
        ];

        let mut wts = Vec::new();
        for (dir, wt_name) in [("forge/gitlab", "api-wt"), ("forge/github", "web-wt")] {
            let repo = sb.path(dir);
            sb.git(&repo, &["switch", "-q", "--detach", "HEAD"]);
            let wt = sb.path(wt_name);
            sb.git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    &wt.display().to_string(),
                    "feature",
                ],
            );
            wts.push(
                detached_core::os::canonical(&wt)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
        session_id = sessions::adopt(&sb.state, &ws, "CI Filter", &wts)
            .unwrap()
            .id;
    });
    let app = &mut app;
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.chip.ci").is_some());

    app.press("secondary-i");
    assert!(app.find("room.ci").is_some_and(|e| e.visible()));

    let row_labels = |cx: &mut VisualTestContext| -> Vec<String> {
        (0usize..20)
            .filter_map(|i| label(cx, ("room.ci.row", i)))
            .collect()
    };
    wait_until(app, |cx| {
        let labels = row_labels(cx);
        labels.iter().any(|l| l.contains("#103"))
            && labels.iter().any(|l| l.contains("#102"))
            && labels.iter().any(|l| l.contains("#101"))
            && labels.iter().any(|l| l.contains("#100"))
            && labels.iter().any(|l| l.contains("#201"))
    });
    let filtered = row_labels(app);
    assert!(filtered.iter().any(|l| l == "gitlab"), "{filtered:?}");
    assert!(filtered.iter().any(|l| l == "github"), "{filtered:?}");
    assert!(
        !filtered.iter().any(|l| l.contains("#104")
            || l.contains("#105")
            || l.contains("#91")
            || l.contains("#202")),
        "unrelated MRs/branches and older main runs stay hidden: {filtered:?}"
    );

    // Clicking the gitlab header collapses its pipelines; clicking again expands them.
    let gl_row = (0usize..20)
        .find(|&i| label(app, ("room.ci.row", i)).as_deref() == Some("gitlab"))
        .unwrap();
    app.click(("room.ci.row", gl_row));
    wait_until(app, |cx| !row_labels(cx).iter().any(|l| l.contains("#103")));
    assert!(row_labels(app).iter().any(|l| l.contains("#201")));
    app.click(("room.ci.row", gl_row));
    wait_until(app, |cx| row_labels(cx).iter().any(|l| l.contains("#103")));

    // Toggling Show all pipelines reveals hidden MRs, branches, and older runs.
    app.click("room.ci.showAll");
    wait_until(app, |cx| {
        let labels = row_labels(cx);
        labels.iter().any(|l| l.contains("#104"))
            && labels.iter().any(|l| l.contains("#105"))
            && labels.iter().any(|l| l.contains("#91"))
            && labels.iter().any(|l| l.contains("#202"))
    });
    app.click("room.ci.showAll");
    wait_until(app, |cx| !row_labels(cx).iter().any(|l| l.contains("#104")));
}

#[gpui_kit::test]
fn room_screens_ci_council_and_processes_use_dense_details(cx: &mut TestAppContext) {
    use std::collections::BTreeMap;

    use detached_core::council::record::{End, Event, Gate, Record, Started, Subject};
    use detached_core::council::run;
    use detached_core::host::{Class, Finding as HostFinding, Judged, Severity, Verdict};
    use detached_forge_fake::{Job, Pipeline, Status};

    let mut session_id = String::new();
    let (mut app, _forge, _seed) = open_forge_setup(cx, |sb, _, seed| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let gl_sha = seed.projects[0].pipelines[0].sha.clone();
        seed.projects[0].pipelines = vec![Pipeline {
            id: 500,
            r#ref: "main".into(),
            sha: gl_sha,
            status: Status::Success,
            jobs: vec![
                Job {
                    id: 5001,
                    name: "build".into(),
                    stage: "build".into(),
                    status: Status::Success,
                    log: "ok\n".into(),
                },
                Job {
                    id: 5004,
                    name: "clippy".into(),
                    stage: "verify".into(),
                    status: Status::Success,
                    log: "clean\n".into(),
                },
                Job {
                    id: 5002,
                    name: "deploy_pg".into(),
                    stage: "gitops".into(),
                    status: Status::Manual,
                    log: String::new(),
                },
                Job {
                    id: 5003,
                    name: "deploy_prod".into(),
                    stage: "gitops".into(),
                    status: Status::Failed,
                    log: "err\n".into(),
                },
            ],
            source: None,
        }];
        let gl_repo = sb.path("forge/gitlab");
        let wt = sb.path("dense-wt");
        sb.git(&gl_repo, &["switch", "-q", "--detach", "HEAD"]);
        sb.git(
            &gl_repo,
            &[
                "worktree",
                "add",
                "-q",
                &wt.display().to_string(),
                "feature",
            ],
        );
        processes::save(
            &sb.state,
            &wt,
            &Definition {
                name: "api".into(),
                command: sleep_command(),
                ..Default::default()
            },
        )
        .unwrap();
        write(&wt, [("src/deeply/nested/touched.rs", "fn touched() {}\n")]);
        let wt_str = detached_core::os::canonical(&wt)
            .unwrap()
            .display()
            .to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Dense Screens", &[wt_str])
            .unwrap()
            .id;

        let head = sb.git(&wt, &["rev-parse", "HEAD"]);
        let dir = run::dir(&sb.state, &wt, "review", "r1").unwrap();
        let rec = Record::create(&dir).unwrap();
        let now = detached_core::council::record::now();
        rec.append(
            now,
            &Event::RunStarted(Box::new(Started {
                subject: Subject {
                    repo: wt.display().to_string(),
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
                session: Some(session_id.clone()),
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
                    title: "Dense finding".into(),
                    body: "Body text".into(),
                    fix: Some("Fix it".into()),
                    file: "src/lib.rs".into(),
                    line: 10,
                    end_line: None,
                    quote: "fn broken() {}".into(),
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
                    quote: "fn broken() {}".into(),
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
    });
    let app = &mut app;
    app.simulate_resize(size(px(1200.), px(820.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    wait_until(app, |cx| cx.find("room.chip.ci").is_some());

    // CI screen: no duplicate detailShowAll, inline single-job row omits "success" text, tooltip has full status.
    app.press("secondary-i");
    wait_until(app, |cx| {
        (0usize..10).any(|i| label(cx, ("room.ci.row", i)).is_some_and(|l| l.contains("#500")))
    });
    assert!(
        app.find("room.ci.detailShowAll").is_none(),
        "repo detail omits duplicated Show all button"
    );
    app.press("down");
    wait_until(app, |cx| {
        cx.find(("room.ci.job", 5001u64)).is_some()
            && cx.find(("room.ci.job", 5004u64)).is_some()
            && cx.find(("room.ci.job", 5002u64)).is_some()
            && cx.find(("room.ci.job", 5003u64)).is_some()
    });
    let build_job = app.find(("room.ci.job", 5001u64)).unwrap();
    assert!(
        build_job.label().is_some_and(|l| l.contains("success")),
        "aria label keeps full status: {:?}",
        build_job.label()
    );
    assert!(
        !painted_exact(app, "success"),
        "success text is omitted beside green dot"
    );
    assert!(painted_exact(app, "manual"));
    assert!(painted_exact(app, "failed"));
    assert!(
        painted_exact(app, "verify /")
            && !painted_exact(app, "VERIFY")
            && !painted_exact(app, "BUILD")
            && !painted_exact(app, "build /")
            && painted_exact(app, "GITOPS"),
        "single-job stages inline `stage / job` without standalone headings; multi-job stages keep headings"
    );
    app.update(|w, cx| w.hover(("room.ci.job", 5001u64), cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "build / build · success"),
        "job tooltip carries full stage and status"
    );

    // Council screen: Inspect finding sits inline in the header, not as a full-width bottom pill.
    app.press("secondary-5");
    wait_until(app, |cx| cx.find("room.council.openFinding").is_some());
    let council_b = app.find("room.council").unwrap().bounds();
    let inspect_b = app.find("room.council.openFinding").unwrap().bounds();
    assert!(
        inspect_b.size.width < council_b.size.width * 0.25,
        "Inspect finding is a compact inline header button: {inspect_b:?} vs {council_b:?}"
    );

    // Processes screen: Open Processes button dropped; Start and Log sit inline on the title row.
    app.press("secondary-6");
    wait_until(app, |cx| cx.find("room.proc.start").is_some());
    assert!(app.find("room.processes.manage").is_none());
    let title_b = app.find("room.proc.title").unwrap().bounds();
    let start_b = app.find("room.proc.start").unwrap().bounds();
    let log_b = app.find("room.proc.log").unwrap().bounds();
    assert!(
        (title_b.center().y - start_b.center().y).abs() <= px(4.)
            && (start_b.top() - log_b.top()).abs() <= px(4.)
            && title_b.right() <= start_b.left() + px(1.),
        "process title and header actions share the top row: title={title_b:?} start={start_b:?} log={log_b:?}"
    );
    app.press("tab");
    wait_until(app, |cx| cx.find("room.file.title").is_some());
    app.update(|w, cx| w.hover("room.file.title", cx));
    settle(app);
    app.executor().advance_clock(Duration::from_millis(500));
    settle(app);
    assert!(
        painted_contains(app, "src/deeply/nested/touched.rs"),
        "truncated touched-file header tooltip carries the full path"
    );
}

#[gpui_kit::test]
fn changes_screen_uses_one_embedded_diff_bar_with_chord_and_path_tooltips(cx: &mut TestAppContext) {
    let mut session_id = String::new();
    let mut api_path = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        std::fs::create_dir_all(api.join("src/nested")).unwrap();
        sb.commit(
            &api,
            "src/nested/feature.txt",
            "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n",
            "Add nested file",
        );
        sb.git(&api, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        write(
            &api,
            [(
                "src/nested/feature.txt",
                "one edited\ntwo\nthree\nfour\nfive\nsix\nseven\neight edited\n",
            )],
        );
        api_path = api.display().to_string();
        session_id = sessions::adopt(&sb.state, &ws, "Bar", &[api_path.clone()])
            .unwrap()
            .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let stats_id = SharedString::from(format!("overview.lines.{api_path}/src/nested/feature.txt"));
    wait_until(app, |cx| {
        cx.find("room.changes.bar").is_some()
            && label(cx, "diff.count").as_deref() == Some("1 of 2")
            && cx.find(stats_id.clone()).is_some()
    });

    assert!(app.find("viewer.header").is_none());
    assert!(app.find("viewer.name").is_none());
    assert!(app.find("viewer.repo").is_none());
    assert!(app.find("diff.pill").is_none());

    let bar = app.find("room.changes.bar").unwrap().bounds();
    assert!(
        bar.size.height <= ui::theme::control::height() + ui::space::XS + px(1.),
        "embedded bar must stay one 32px row: {bar:?}"
    );
    let ids: [ElementId; 8] = [
        "room.changes.repo".into(),
        "room.changes.path".into(),
        "room.base".into(),
        stats_id.into(),
        "diff.count".into(),
        "diff.prev".into(),
        "diff.next".into(),
        "overview.fullDiff".into(),
    ];
    for id in ids {
        let b = app.find(id.clone()).unwrap().bounds();
        assert!(
            b.top() >= bar.top() - px(1.) && b.bottom() <= bar.bottom() + px(1.),
            "{id:?} must stay on one bar row: item={b:?} bar={bar:?}"
        );
    }
    let mode = app
        .update(|w, _| w.within("diff.mode").find(1usize))
        .bounds();
    assert!(
        mode.top() >= bar.top() - px(1.) && mode.bottom() <= bar.bottom() + px(1.),
        "diff.mode must stay on one bar row: mode={mode:?} bar={bar:?}"
    );

    app.click("diff.next");
    wait_until(app, |cx| {
        label(cx, "diff.count").as_deref() == Some("2 of 2")
    });
    app.press("shift-f7");
    wait_until(app, |cx| {
        label(cx, "diff.count").as_deref() == Some("1 of 2")
    });

    let next_chord = app.update(|_, cx| detached_app::keymap::chord_for("diff.next", cx));
    let prev_chord = app.update(|_, cx| detached_app::keymap::chord_for("diff.prev", cx));
    assert!(!next_chord.is_empty() && !prev_chord.is_empty());
    assert_hover_tip(app, "diff.next", &next_chord);
    assert_hover_tip(app, "diff.prev", &prev_chord);
    assert_hover_tip(app, "room.changes.path", "api/src/nested/feature.txt");
    assert_hover_tip(app, "room.base", "origin/HEAD → worktree");
}

#[gpui_kit::test]
fn inline_diff_note_card_is_two_lines_and_footer_stays_one_row_with_tooltips(
    cx: &mut TestAppContext,
) {
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let api = worktree(sb, "api", "topic");
        let web = worktree(sb, "web", "topic");
        write(&api, [("README.md", "edited\n")]);
        write(&web, [("web.txt", "web added\n")]);
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "Notes",
            &[api.display().to_string(), web.display().to_string()],
        )
        .unwrap()
        .id;
    });
    app.simulate_resize(size(px(1400.), px(900.)));
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.press("secondary-3");
    let find_row = |app: &mut VisualTestContext, wanted: &str| {
        (0usize..6)
            .map(|i| ("room.changes.row", i))
            .find(|&id| label(app, id).as_deref() == Some(wanted))
    };
    let has_line = |app: &mut VisualTestContext, source: &str| {
        app.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("source")
                .into_iter()
                .any(|e| e.label() == Some(source))
        })
    };
    wait_until(app, |cx| {
        find_row(cx, "README.md").is_some() && find_row(cx, "web.txt").is_some()
    });
    let api_row = find_row(app, "README.md").unwrap();
    app.click(api_row);
    wait_until(app, |cx| has_line(cx, "edited"));
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Short inline note.");
    app.click("room.notes.save");
    wait_until(app, |cx| cx.find("room.note.card").is_some());

    app.update(|w, cx| {
        w.render_frame(cx);
        assert!(
            !texts(w)
                .iter()
                .any(|t| t.visible() && t.text().contains("queued for batch")),
            "inline note card must drop 'queued for batch'"
        );
    });
    let card = app.find("room.note.card").unwrap().bounds();
    assert!(!app.find("room.note.edit").unwrap().visible());
    assert!(!app.find("room.note.resolve").unwrap().visible());
    app.update(|w, cx| w.hover("room.note.card", cx));
    settle(app);
    assert!(app.find("room.note.edit").unwrap().visible());
    assert!(app.find("room.note.resolve").unwrap().visible());
    let resolve = app.find("room.note.resolve").unwrap().bounds();
    let body = app.find("room.note.body").unwrap().bounds();
    assert!(
        resolve.right() <= card.right() + px(1.)
            && body.top() >= resolve.bottom()
            && (body.top() - resolve.bottom()) <= ui::space::MD,
        "note card must stack 2 tight lines: card={card:?} resolve={resolve:?} body={body:?}"
    );

    let send = app.find("room.notes.send").unwrap().bounds();
    for id in [
        "room.notes.toggle",
        "room.notes.place",
        "room.notes.clear",
        "room.notes.choose",
    ] {
        let b = app.find(id).unwrap().bounds();
        assert!(
            (b.center().y - send.center().y).abs() <= px(4.),
            "{id} must sit on the same footer row as send: item={b:?} send={send:?}"
        );
    }
    assert_hover_tip(app, "room.notes.toggle", "api/README.md (L1)");
    assert_hover_tip(app, "room.notes.clear", "Clear 1 note");

    let web_row = find_row(app, "web.txt").unwrap();
    app.click(web_row);
    wait_until(app, |cx| has_line(cx, "web added"));
    app.update(|w, cx| w.within(("new", 0usize)).click(("line", 0usize), cx));
    wait_until(app, |cx| cx.find("room.notes.input").is_some());
    app.input("Second file note.");
    app.click("room.notes.save");
    wait_until(app, |cx| {
        label(cx, "room.notes.place").as_deref() == Some("2 files")
    });
    assert_hover_tip(app, "room.notes.toggle", "api/README.md, web/web.txt");
}
