//! Chat paste chips, image/file attachments, quick look, and session attachment scope tests.

use super::*;

#[gpui_kit::test]
fn a_long_paste_becomes_a_chip_and_a_short_one_enters_the_input(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    paste(cx, "short");
    assert_eq!(composer(cx).value(), Some("short"));
    assert!(cx.find("chat.paste.0").is_none());
    paste(cx, &rows(21));
    assert_eq!(
        composer(cx).value(),
        Some("short"),
        "the input is as it was"
    );
    assert_eq!(
        label(cx, "chat.paste.0").as_deref(),
        Some("Pasted, 21 lines")
    );
    paste(cx, &"x".repeat(2001));
    assert_eq!(label(cx, "chat.paste.1").as_deref(), Some("Pasted, 1 line"));
    assert_eq!(composer(cx).value(), Some("short"));
}

#[gpui_kit::test]
fn send_delivers_the_input_and_each_paste_in_order(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let (a, b) = (rows(25), format!("{}\ntail", rows(22)));
    paste(cx, &a);
    paste(cx, &b);
    assert_eq!(
        cx.find("chat.send").unwrap().disabled(),
        None,
        "chips alone can be sent"
    );
    cx.input("typed");
    cx.press("enter");
    // The echo can push the long message off screen, where the list draws nothing.
    let sent = format!("typed\n\n{a}\n\n{b}");
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            kernel::session::all(cx).any(|s| {
                (s.read(cx).items.iter())
                    .any(|i| matches!(i, kernel::session::Item::User(t) if *t == sent))
            })
        })
    });
    assert!(cx.find("chat.paste.0").is_none(), "Send empties the chips");
}

#[gpui_kit::test]
fn a_click_expands_a_chip_into_the_input_and_remove_drops_it(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let (a, b) = (rows(30), rows(40));
    paste(cx, &a);
    paste(cx, &b);
    cx.click("chat.paste.0.remove");
    assert_eq!(
        label(cx, "chat.paste.0").as_deref(),
        Some("Pasted, 40 lines")
    );
    assert!(cx.find("chat.paste.1").is_none());
    assert_eq!(
        composer(cx).value(),
        Some(""),
        "remove does not put it back"
    );
    cx.click("chat.paste.0");
    assert!(cx.find("chat.paste.0").is_none());
    assert_eq!(composer(cx).value(), Some(b.as_str()));
}

// The drop target shares `attach` with the paste, and a headless window cannot drop files from the
// OS, so files come in through the clipboard's `ExternalPaths`.
#[gpui_kit::test]
fn a_pasted_image_becomes_a_chip_and_goes_with_the_message(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    assert_eq!(label(cx, "chat.attached.0").as_deref(), Some("Image 1"));
    assert_eq!(
        cx.find("chat.send").unwrap().disabled(),
        None,
        "an attachment alone can be sent"
    );
    cx.input("fake: parts");
    cx.press("enter");
    wait_for_item(cx, "image:image/png");
    assert!(items(cx).iter().any(|i| i == "Attached: Image 1"));
    assert!(
        cx.find("chat.attached.0").is_none(),
        "Send empties the chips"
    );
}

#[gpui_kit::test]
fn attachments_are_numbered_across_the_chat_and_the_agent_gets_their_names(
    cx: &mut TestAppContext,
) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image.clone()));
    paste_item(cx, ClipboardEntry::Image(image));
    assert_eq!(label(cx, "chat.attached.0").as_deref(), Some("Image 1"));
    assert_eq!(label(cx, "chat.attached.1").as_deref(), Some("Image 2"));
    say(cx, "labels");
    wait_for_item(cx, "[Image 1],[Image 2]");
    assert!(items(cx).iter().any(|i| i == "Attached: Image 1, Image 2"));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "hi").unwrap();
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 3 · notes.txt")
    });
    say(cx, "labels");
    wait_for_item(cx, "[File 3 · notes.txt]");
    assert!(
        items(cx)
            .iter()
            .any(|i| i == "Attached: File 3 · notes.txt")
    );
}

#[gpui_kit::test]
fn a_click_on_an_attachment_shows_its_saved_copy_in_quick_look(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "kept").unwrap();
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.1").is_some_and(|l| !l.contains("reading"))
    });
    say(cx, "parts");
    wait_for_item(cx, "Attached: Image 1, File 2 · notes.txt");
    idle(cx);
    let saved = cx.update(|_, cx| {
        kernel::session::all(cx)
            .find_map(|s| {
                s.read(cx).items.iter().find_map(|i| match i {
                    kernel::session::Item::Attached(c) => c[1].saved.clone(),
                    _ => None,
                })
            })
            .unwrap()
    });
    wait_until(cx, |_| saved.exists());
    std::fs::remove_file(&file).unwrap();
    cx.click("chat.input");
    assert_eq!(composer(cx).focused(), Some(true));
    cx.click("chat.attachment.File 2 · notes.txt");
    wait_until(cx, |cx| cx.find("ql.code").is_some());
    assert_eq!(label(cx, "ql.peek").as_deref(), Some("File 2 · notes.txt"));
    cx.press("right");
    wait_until(cx, |cx| {
        label(cx, "ql.peek").as_deref() == Some("Image 1") && cx.find("ql.image").is_some()
    });
    cx.press("escape");
    assert!(cx.find("ql.peek").is_none());
    assert_eq!(composer(cx).focused(), Some(true));

    cx.update(|w, cx| w.blur(cx));
    cx.press("f");
    let chord = cx.update(|w, cx| {
        w.render_frame(cx);
        gpui_kit::base::test_support::snapshots(w)
            .iter()
            .find(|node| {
                node.visible()
                    && node.description() == Some("File 2 · notes.txt")
                    && node
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            })
            .and_then(|node| node.label().map(str::to_owned))
            .expect("saved attachment is a keyboard target")
    });
    for key in chord.chars() {
        cx.press(&key.to_string());
    }
    wait_until(cx, |cx| {
        label(cx, "ql.peek").as_deref() == Some("File 2 · notes.txt")
    });
    cx.press("escape");
    assert!(cx.find("ql.peek").is_none());
}

#[gpui_kit::test]
fn an_old_chip_without_a_saved_copy_stays_text(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let old: detached_core::backend::Chip =
        serde_json::from_str(r#"{"name":"image.png","kind":"Image"}"#).unwrap();
    assert_eq!(old.saved, None);
    say(cx, "hi");
    wait_for_item(cx, "said hi");
    cx.update(|_, cx| {
        let s = kernel::session::all(cx).next().unwrap();
        s.update(cx, |s, cx| {
            s.items.push(kernel::session::Item::Attached(vec![old]));
            cx.notify();
        });
    });
    wait_for_item(cx, "Attached: image.png");
    assert!(cx.find("chat.attachment.image.png").is_none());
}

#[gpui_kit::test]
fn a_file_goes_with_its_text_and_a_big_one_as_a_link(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let (small, big) = (dir.path().join("small.txt"), dir.path().join("big.bin"));
    std::fs::write(&small, "hello").unwrap();
    std::fs::write(&big, vec![0u8; 150_000]).unwrap();
    paste_files(cx, &[&small, &big]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 1 · small.txt")
            && label(cx, "chat.attached.1").as_deref() == Some("File 2 · big.bin")
    });
    cx.input("fake: parts");
    cx.press("enter");
    wait_for_item(cx, "text,text,text");
    assert!(
        items(cx)
            .iter()
            .any(|i| i == "Attached: File 1 · small.txt, File 2 · big.bin")
    );
}

#[gpui_kit::test]
fn a_file_with_nul_bytes_goes_as_a_link(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nul.dat");
    std::fs::write(&file, b"ab\0cd").unwrap();
    paste_files(cx, &[&file]);
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").as_deref() == Some("File 1 · nul.dat")
    });
    say(cx, "parts");
    wait_for_item(cx, "Attached: File 1 · nul.dat");
    cx.update(|_, cx| {
        let link = kernel::session::all(cx).any(|s| {
            s.read(cx).items.iter().any(|i| {
                matches!(i, kernel::session::Item::Attached(c)
                    if c[0].kind == detached_core::backend::ChipKind::Link)
            })
        });
        assert!(link, "a file with NUL bytes goes as a link");
    });
}

#[gpui_kit::test]
fn a_file_that_cannot_be_read_holds_the_message_back(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let dir = tempfile::tempdir().unwrap();
    paste_files(cx, &[dir.path()]);
    assert!(
        cx.find("chat.attached.0").is_some(),
        "the chip is there at once"
    );
    wait_until(cx, |cx| {
        label(cx, "chat.attached.0").is_some_and(|l| !l.contains("reading"))
    });
    say(cx, "hello");
    assert!(cx.find("chat.attached.0").is_some());
    assert!(!items(cx).iter().any(|i| i.contains("hello")));
}

#[gpui_kit::test]
fn an_image_over_5_mb_is_refused_on_send(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![0; (5 << 20) + 1]);
    paste_item(cx, ClipboardEntry::Image(image));
    cx.press("enter");
    assert!(cx.find("chat.attached.0").is_some());
    assert!(!items(cx).iter().any(|i| i.starts_with("You:")));
}

#[gpui_kit::test]
fn a_whitespace_only_paste_makes_no_chip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    paste(
        cx,
        &"
"
        .repeat(40),
    );
    assert!(cx.find("chat.paste.0").is_none());
}

#[gpui_kit::test]
fn a_queued_prompt_of_attachments_is_named_by_its_first_chip(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    say(cx, "one; wait g1");
    wait_for_item(cx, "said one");
    say(cx, "zero");
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image.clone()));
    paste_item(cx, ClipboardEntry::Image(image));
    cx.press("enter");
    wait_until(cx, |cx| cx.find("chat.queue.1").is_some());
    assert_eq!(label(cx, "chat.queue.0").as_deref(), Some("zero"));
    assert_eq!(label(cx, "chat.queue.1").as_deref(), Some("Image 1 +1"));
}

#[gpui_kit::test]
fn remove_drops_an_attachment(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let image = Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
    paste_item(cx, ClipboardEntry::Image(image));
    cx.click("chat.attached.0.remove");
    assert!(cx.find("chat.attached.0").is_none());
    assert!(
        cx.find("chat.send").unwrap().disabled().is_some(),
        "nothing is left to send"
    );
}

#[gpui_kit::test]
fn multi_repo_session_chat_attachments_mentions_and_relative_links_cover_sibling_repos(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions;

    let mut session_id = String::new();
    let mut api_wt = PathBuf::new();
    let mut web_wt = PathBuf::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let api = repo(sb, "api");
        let web = repo(sb, "web");
        let a_tree = sb.root().join("api-wt");
        let w_tree = sb.root().join("web-wt");
        sb.git(
            &api,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &a_tree.display().to_string(),
            ],
        );
        sb.git(
            &web,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &w_tree.display().to_string(),
            ],
        );
        api_wt = detached_core::os::canonical(&a_tree).unwrap();
        web_wt = detached_core::os::canonical(&w_tree).unwrap();
        std::fs::write(api_wt.join("shared.txt"), "api shared\n").unwrap();
        std::fs::write(web_wt.join("web-only.txt"), "hello from web\nline two\n").unwrap();
        std::fs::write(web_wt.join("shared.txt"), "web shared\n").unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session_id = sessions::adopt(&sb.state, &ws, "Multi", &[api_wt.display().to_string()])
            .unwrap()
            .id;
    });
    let web_str = web_wt.display().to_string();
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    wait_until(app, |cx| cx.find("chat.composer").is_some());

    // Add `web` to the session while the chat is already open before turn 1.
    let add = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx).scope().edit_session(
            cx,
            kernel::calls::EditSession::AddExisting {
                id: session_id.clone(),
                path: web_str.clone(),
            },
        )
    });
    app.foreground_executor().block_test(add).unwrap();
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_repos().iter().any(|r| r.path == web_str))
    });

    // Item 8: attaching a sibling `web` file before turn 1 is not marked outside the repo.
    let web_file = web_wt.join("web-only.txt");
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("web-only.txt"))
    });
    let tip = description(app, "chat.attached.0").expect("attachment tooltip");
    assert!(
        tip.contains("Sent with its contents") && !tip.contains("outside the repo"),
        "sibling repo attachment must not be marked outside: {tip:?}"
    );
    app.click("chat.attached.0.remove");
    wait_until(app, |cx| cx.find("chat.attached.0").is_none());

    // Item 9: `@` mentions query live session repos and prefix with `<repo-name>/`.
    app.click("chat.input");
    app.input("@web-only");
    wait_until(app, |cx| {
        label(cx, ("chat.suggest", 0usize)).as_deref() == Some("web-only.txt")
    });
    app.press("tab");
    assert_eq!(composer(app).value(), Some("@web/web-only.txt "));

    // Clear input and send turns whose answers link relatively to `web` files (Item 10).
    for _ in 0..25 {
        app.press("backspace");
    }
    say(app, "say [Bare web](web-only.txt#L2)");
    idle(app);

    click_agent_link(app, "Bare web");
    wait_until(app, |cx| cx.find("doc.file.web-only.txt").is_some());
    assert!(app.workspace(|w, cx| matches!(
        w.view(cx).shown(),
        Some(Doc::File(loc)) if loc.repo == web_str && loc.path == "web-only.txt" && loc.line == Some(2)
    )));

    // Switch back to the chat and click a `<repo-name>/<path>` link to disambiguate `shared.txt`.
    app.click("chat.input");
    say(app, "say [Prefixed web](web/shared.txt)");
    idle(app);
    let link_bounds = |cx: &mut VisualTestContext, text: &str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w)
                .into_iter()
                .find(|t| t.visible() && t.text() == text)
                .map(|t| t.bounds())
        })
    };
    wait_until(app, |cx| link_bounds(cx, "Prefixed web").is_some());
    let b = link_bounds(app, "Prefixed web").unwrap();
    app.update(|w, cx| {
        let origin = w.find("chat.items").bounds().origin;
        let at = point(b.left() + px(3.), b.center().y) - origin;
        w.click_at("chat.items", at, cx);
    });
    wait_until(app, |cx| cx.find("doc.file.shared.txt").is_some());
    assert!(app.workspace(|w, cx| matches!(
        w.view(cx).shown(),
        Some(Doc::File(loc)) if loc.repo == web_str && loc.path == "shared.txt"
    )));
}

#[gpui_kit::test]
fn single_repo_chat_and_removed_session_repo_mark_sibling_attachments_outside(
    cx: &mut TestAppContext,
) {
    use detached_core::sessions;

    let mut api_dir = PathBuf::new();
    let mut web_dir = PathBuf::new();
    let mut session_id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        api_dir = repo(sb, "api");
        web_dir = repo(sb, "web");
        std::fs::write(web_dir.join("sibling.txt"), "from web\n").unwrap();
        let a_tree = sb.root().join("api-wt");
        let w_tree = sb.root().join("web-wt");
        sb.git(
            &api_dir,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &a_tree.display().to_string(),
            ],
        );
        sb.git(
            &web_dir,
            &[
                "worktree",
                "add",
                "-b",
                "topic",
                &w_tree.display().to_string(),
            ],
        );
        std::fs::write(w_tree.join("drop-me.txt"), "from web wt\n").unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        session_id = sessions::adopt(
            &sb.state,
            &ws,
            "DropTest",
            &[a_tree.display().to_string(), w_tree.display().to_string()],
        )
        .unwrap()
        .id;
    });
    let api_str = api_dir.display().to_string();
    let web_file = web_dir.join("sibling.txt");
    let is_outside = |app: &mut VisualTestContext| {
        description(app, "chat.attached.0").is_some_and(|t| t.contains("outside the repo"))
    };

    // Single-repo chat on `api`: attaching a `web` file is marked outside before and after turn 1.
    app.workspace(|w, cx| w.set_current(Some(api_str.clone()), cx));
    settle(app);
    app.update(|_, cx| detached_app::chat::show(api_str.clone(), cx));
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("sibling.txt"))
    });
    assert!(
        is_outside(app),
        "single-repo chat must mark sibling repo attachment outside before turn 1"
    );
    app.click("chat.attached.0.remove");
    wait_until(app, |cx| cx.find("chat.attached.0").is_none());

    app.click("chat.input");
    say(app, "say hi");
    idle(app);
    paste_files(app, &[&web_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("sibling.txt"))
    });
    assert!(
        is_outside(app),
        "single-repo chat must mark sibling repo attachment outside after turn 1"
    );

    // Named session chat before turn 1: dropping `web` stops stale `checkouts` from matching it.
    app.click(SharedString::from(format!("sessions.row.{session_id}")));
    app.update(|w, cx| detached_app::actions::dispatch(w, cx, "agent.chat"));
    wait_until(app, |cx| cx.find("chat.composer").is_some());
    let web_wt = app.workspace(|w, cx| {
        w.view(cx)
            .session_repos()
            .iter()
            .find(|r| r.name == "web")
            .unwrap()
            .path
            .clone()
    });
    let web_repo = web_dir.display().to_string();
    let drop_job = app.update(|_, cx| {
        kernel::workspace::Workspace::get(cx).scope().edit_session(
            cx,
            kernel::calls::EditSession::Drop {
                id: session_id.clone(),
                repo: web_repo.clone(),
            },
        )
    });
    app.foreground_executor().block_test(drop_job).unwrap();
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_repos().iter().all(|r| r.path != web_wt))
    });
    let dropped_file = PathBuf::from(&web_wt).join("drop-me.txt");
    paste_files(app, &[&dropped_file]);
    wait_until(app, |cx| {
        label(cx, "chat.attached.0")
            .is_some_and(|l| !l.contains("reading") && l.contains("drop-me.txt"))
    });
    assert!(
        is_outside(app),
        "dropped session repo file must be marked outside even before turn 1"
    );
}
