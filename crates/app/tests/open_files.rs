use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use crate::common::*;
use detached_app::{actions, dock, files, shell};
use detached_core::os::canonical;
use detached_core::sessions;
use gpui_kit::base::test_support::{snapshots, texts};
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{ElementId, SharedString, TestAppContext, VisualTestContext};
use kernel::doc::Doc;
use kernel::invalidate;

fn editor(cx: &mut VisualTestContext) -> Option<ElementSnapshot> {
    let code = ElementId::from("viewer.code");
    cx.update(|w, cx| {
        w.render_frame(cx);
        w.find_all("input-state")
            .into_iter()
            .find(|e| e.visible() && e.path().contains(&code))
    })
}

pub fn editor_text(cx: &mut VisualTestContext) -> Option<String> {
    editor(cx)?.value().map(String::from)
}

/// What a focus wait saw: the editor's (value, focused), the shown document, the focused element.
fn focus(cx: &mut VisualTestContext) -> String {
    let editor = editor(cx).map(|e| (e.value().map(String::from), e.focused()));
    let shown = cx.workspace(|w, cx| format!("{:?}", w.view(cx).shown()));
    let focused = cx.update(|w, _| {
        (snapshots(w).into_iter())
            // `focused` panics on a control with an untracked focus handle, such as an icon button.
            .filter(|e| {
                catch_unwind(AssertUnwindSafe(|| e.focused()))
                    .ok()
                    .flatten()
                    == Some(true)
            })
            .map(|e| e.path().to_vec())
            .max_by_key(Vec::len)
    });
    format!("editor {editor:?}, shown {shown}, focused {focused:?}")
}

fn open(cx: &mut VisualTestContext, file: &Path) {
    let paths = vec![file.to_path_buf()];
    cx.update(|_, cx| files::open_paths(cx, paths));
    settle(cx);
}

fn tab(path: &Path) -> String {
    canonical(path).unwrap().display().to_string()
}

#[gpui_kit::test]
fn a_repo_file_opens_in_the_session_that_holds_it(cx: &mut TestAppContext) {
    let (mut main, mut linked, mut id) = (PathBuf::new(), PathBuf::new(), String::new());
    let cx = &mut open_app_with(cx, |sb| {
        main = repo(sb, "api");
        linked = sb.path("api-topic");
        let to = linked.display().to_string();
        sb.git(&main, &["worktree", "add", "-b", "topic", &to]);
        write(&main, [("main.txt", "in main")]);
        write(&linked, [("topic.txt", "in the session")]);
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        id = sessions::adopt(&sb.state, &ws, "Topic", &[to]).unwrap().id;
    });
    let shown = |cx: &mut VisualTestContext| {
        cx.workspace(|w, cx| {
            (
                w.view(cx).session_id().to_string(),
                w.view(cx).shown().cloned(),
            )
        })
    };

    open(cx, &linked.join("topic.txt"));
    wait_until(cx, |cx| {
        editor_text(cx).as_deref() == Some("in the session")
    });
    let (session, doc) = shown(cx);
    assert_eq!(session, id);
    assert!(
        matches!(doc, Some(Doc::File(l)) if l.path == "topic.txt" && l.repo.ends_with("api-topic"))
    );

    open(cx, &main.join("main.txt"));
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("in main"));
    let (session, doc) = shown(cx);
    assert_eq!(session, sessions::MAIN);
    assert!(matches!(doc, Some(Doc::File(l)) if l.path == "main.txt"));
    assert!(cx.find("doc.file.main.txt").is_some());
}

#[gpui_kit::test]
fn a_file_outside_every_repo_opens_as_a_plain_tab(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "plain text").unwrap();
    open(cx, &file);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("plain text"));
    assert!(
        cx.find(SharedString::from(format!("doc.loose.{}", tab(&file))))
            .is_some()
    );
    assert!(cx.find("loose.add").is_none());
}

#[gpui_kit::test]
fn loose_markdown_previews_edits_and_reloads_from_disk(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let file = cx.sb.path("notes.MARKDOWN");
    std::fs::write(&file, "# Original").unwrap();
    open(cx, &file);
    let heading = |cx: &mut VisualTestContext, title: &str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            texts(w).iter().any(|t| t.visible() && t.text() == title)
        })
    };
    wait_until(cx, |cx| {
        cx.find("markdown").is_some() && heading(cx, "Original")
    });

    cx.update(|w, cx| w.within("viewer.md").click(("option", 1usize), cx));
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("# Original"));
    cx.press("secondary-a");
    cx.input("# Draft");
    wait_until(cx, |cx| changed(cx, &file));
    cx.update(|w, cx| actions::run(w, cx, "markdown.preview"));
    wait_until(cx, |cx| heading(cx, "Draft"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Original");
    assert!(changed(cx, &file));

    cx.press("secondary-s");
    wait_until(cx, |cx| !changed(cx, &file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "# Draft");
    std::fs::write(&file, "# Changed on disk").unwrap();
    cx.update(|_, cx| invalidate::activated(cx));
    wait_until(cx, |cx| heading(cx, "Changed on disk"));
}

#[gpui_kit::test]
fn a_link_of_loose_markdown_to_no_file_says_so(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let file = cx.sb.path("notes.md");
    std::fs::write(&file, "[Gone](gone.md)").unwrap();
    open(cx, &file);
    click_agent_link(cx, "Gone");
    wait_until(cx, |cx| {
        cx.activity(|a, _| {
            (a.notices.iter().filter_map(|n| n.body.as_deref()))
                .any(|why| why.starts_with("There is no file") && why.ends_with("gone.md."))
        })
    });
}

#[gpui_kit::test]
fn images_open_in_loose_and_repo_tabs(cx: &mut TestAppContext) {
    let mut rev = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "api");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10"/>"#;
        rev = sb.commit(&root, "logo.svg", svg, "image");
    });
    let loose = cx.sb.path("sample.PPM");
    std::fs::write(&loose, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    open(cx, &loose);
    wait_until(cx, |cx| cx.find("file.image").is_some());
    assert!(cx.find(loose_id(&loose)).is_some());
    assert!(editor_text(cx).is_none());

    std::fs::write(&loose, "broken").unwrap();
    cx.update(|_, cx| invalidate::activated(cx));
    wait_until(cx, |cx| cx.find("file.placeholder").is_some());
    assert!(cx.find("file.image").is_none());

    let repo = cx.sb.path("repos/api");
    let logo = repo.join("logo.svg");
    open(cx, &logo);
    wait_until(cx, |cx| cx.find("file.image").is_some());
    assert!(cx.find("doc.file.logo.svg").is_some());
    assert!(editor_text(cx).is_none());

    std::fs::remove_file(&logo).unwrap();
    cx.update(|_, cx| invalidate::status(cx, repo.to_str().unwrap()).detach());
    wait_until(cx, |cx| cx.find("file.placeholder").is_some());
    cx.update(|_, cx| {
        files::open(
            cx,
            files::Location {
                repo: repo.display().to_string(),
                rev: Some(rev),
                path: "logo.svg".into(),
                line: None,
                doc: None,
            },
        )
    });
    wait_until(cx, |cx| cx.find("file.image").is_some());
    assert!(
        cx.workspace(|w, cx| matches!(w.view(cx).shown(), Some(Doc::File(l)) if l.rev.is_some()))
    );
}

#[gpui_kit::test]
fn a_loose_file_in_a_git_repo_offers_to_add_it_to_the_workspace(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let outside = cx.sb.path("outside");
    std::fs::create_dir(&outside).unwrap();
    cx.sb.git(&outside, &["init", "-q"]);
    write(&outside, [("f.txt", "outside text")]);
    open(cx, &outside.join("f.txt"));
    wait_until(cx, |cx| cx.find("loose.add").is_some());
    assert_eq!(editor_text(cx).as_deref(), Some("outside text"));

    cx.click("loose.add");
    wait_until(cx, |cx| cx.find("doc.file.f.txt").is_some());
    let listed = cx.workspace(|w, cx| w.view(cx).repos().iter().any(|r| r.name == "outside"));
    assert!(listed);
}

fn loose_id(file: &Path) -> SharedString {
    format!("doc.loose.{}", tab(file)).into()
}

fn changed(cx: &mut VisualTestContext, file: &Path) -> bool {
    let tab = cx.find(loose_id(file));
    tab.and_then(|t| t.label().map(|l| l.ends_with(", not saved"))) == Some(true)
}

/// A loose file with `text`, opened and loaded.
fn opened(cx: &mut VisualTestContext, name: &str, text: &str) -> PathBuf {
    let file = detached_core::git::testutil::folder().join(name);
    std::fs::write(&file, text).unwrap();
    open(cx, &file);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some(text));
    file
}

/// The files of all repositories, where the ones left open come back.
fn open_tool(cx: &mut VisualTestContext) {
    open_all(cx);
    cx.click("tool.Project");
    settle(cx);
}

fn close_tab(cx: &mut VisualTestContext, file: &Path) {
    crate::common::close_tab(cx, loose_id(file));
}

#[gpui_kit::test]
fn several_files_opened_at_once_each_open_in_a_tab(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let dir = tempfile::tempdir().unwrap();
    let files: Vec<_> = ["a.txt", "b.txt", "c.txt"]
        .map(|n| dir.path().join(n))
        .into();
    for f in &files {
        std::fs::write(f, "x").unwrap();
    }
    cx.update(|_, cx| files::open_paths(cx, files.clone()));
    wait_until(cx, |cx| {
        files.iter().all(|f| cx.find(loose_id(f)).is_some())
    });
}

#[gpui_kit::test]
fn a_loose_file_is_edited_and_saved(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let file = opened(cx, "notes.txt", "plain\ntext\n");
    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| changed(cx, &file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "plain\ntext\n");
    cx.press("secondary-s");
    wait_until(cx, |cx| !changed(cx, &file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xplain\ntext\n");
}

#[gpui_kit::test]
fn closing_a_changed_tab_asks_to_save_or_discard(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let file = opened(cx, "notes.txt", "text");
    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| changed(cx, &file));
    close_tab(cx, &file);
    assert!(cx.find("closing").is_some());
    cx.click("closing.cancel");
    settle(cx);
    assert!(cx.find(loose_id(&file)).is_some());
    close_tab(cx, &file);
    cx.click("closing.main");
    wait_until(cx, |cx| cx.find(loose_id(&file)).is_none());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xtext");

    let other = opened(cx, "other.txt", "text");
    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| changed(cx, &other));
    close_tab(cx, &other);
    cx.click("closing.go");
    wait_until(cx, |cx| cx.find(loose_id(&other)).is_none());
    assert_eq!(std::fs::read_to_string(&other).unwrap(), "text");
}

#[gpui_kit::test]
fn a_change_on_disk_reloads_a_clean_buffer_and_is_offered_to_a_changed_one(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app(cx);
    let file = cx.sb.path("notes.txt");
    std::fs::write(&file, "first").unwrap();
    open(cx, &file);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("first"));
    let activate = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| invalidate::activated(cx));
        settle(cx);
    };
    std::fs::write(&file, "second").unwrap();
    activate(cx);
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("second"));

    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| changed(cx, &file));
    std::fs::write(&file, "third").unwrap();
    activate(cx);
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    let refused = |cx: &mut VisualTestContext| {
        wait_until(cx, |cx| {
            cx.activity(|a, _| {
                a.message()
                    .as_ref()
                    .is_some_and(|m| m.error && m.text.contains("changed on disk"))
            })
        });
        assert!(changed(cx, &file) && cx.find("code.changed").is_some());
        assert_eq!(std::fs::read(&file).unwrap(), b"third");
        assert_eq!(editor_text(cx).as_deref(), Some("Xsecond"));
        cx.activity(|a, _| a.notices.clear());
    };
    cx.click("file.save");
    refused(cx);
    cx.press("secondary-s");
    refused(cx);
    close_tab(cx, &file);
    assert!(cx.find("closing").is_some());
    cx.click("closing.main");
    refused(cx);

    std::fs::write(&file, "latest").unwrap();
    cx.click("code.reload");
    wait_until(cx, |cx| editor_text(cx).as_deref() == Some("latest"));
    assert_eq!(std::fs::read(&file).unwrap(), b"latest");
    assert!(!changed(cx, &file) && cx.find("code.changed").is_none());

    cx.input("Y");
    wait_until(cx, |cx| changed(cx, &file));
    std::fs::write(&file, "fourth").unwrap();
    activate(cx);
    wait_until(cx, |cx| cx.find("code.changed").is_some());
    cx.click("code.keep");
    activate(cx);
    settle(cx);
    assert!(cx.find("code.changed").is_none());
    assert_eq!(editor_text(cx).as_deref(), Some("Ylatest"));
    assert!(changed(cx, &file));
    assert_eq!(std::fs::read(&file).unwrap(), b"fourth");
    cx.click("file.save");
    wait_until(cx, |cx| !changed(cx, &file));
    assert_eq!(editor_text(cx).as_deref(), Some("Ylatest"));
    assert_eq!(std::fs::read(&file).unwrap(), b"Ylatest");
}

#[gpui_kit::test]
fn closing_two_config_files_identifies_both_repositories_and_keeps_the_failed_draft(
    cx: &mut TestAppContext,
) {
    let app = &mut open_app_with(cx, |sb| {
        for name in ["api", "web"] {
            let repo = repo(sb, name);
            write(&repo, [("settings/config.json", name)]);
        }
    });
    let api = app.sb.path("repos/api/settings/config.json");
    let web = app.sb.path("repos/web/settings/config.json");
    for (path, initial) in [(&api, "api"), (&web, "web")] {
        open(app, path);
        wait_until_or(
            app,
            |cx| {
                editor(cx).is_some_and(|e| e.focused() == Some(true) && e.value() == Some(initial))
            },
            focus,
        );
        act(app, "file.edit");
        app.input("X");
        wait_until_or(
            app,
            |cx| editor_text(cx).as_deref() == Some(&format!("X{initial}")),
            focus,
        );
    }
    let confirm = |cx: &mut VisualTestContext| {
        assert!(!cx.simulate_close());
        settle(cx);
        let detail = label(cx, "closing.says").expect("both open drafts need a decision");
        let mut listed: Vec<_> = detail.lines().collect();
        listed.sort();
        assert_eq!(listed, ["api · config.json", "web · config.json"]);
    };
    confirm(app);
    app.click("closing.cancel");
    settle(app);
    for (path, text) in [(&api, "Xapi"), (&web, "Xweb")] {
        open(app, path);
        wait_until_or(app, |cx| editor_text(cx).as_deref() == Some(text), focus);
    }
    std::fs::write(&web, "external").unwrap();
    confirm(app);
    app.click("closing.main");
    let dirty_tabs = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("doc.file.settings/config.json")
                .into_iter()
                .filter(|t| t.label().is_some_and(|l| l.ends_with(", not saved")))
                .count()
        })
    };
    wait_until_or(
        app,
        |cx| {
            std::fs::read_to_string(&api).is_ok_and(|s| s == "Xapi")
                && dirty_tabs(cx) == 1
                && cx.find("code.keep").is_some()
        },
        |cx| {
            format!(
                "api={:?}, dirty_tabs={}, keep={}, {}",
                std::fs::read_to_string(&api),
                dirty_tabs(cx),
                cx.find("code.keep").is_some(),
                focus(cx),
            )
        },
    );
    assert_eq!(editor_text(app).as_deref(), Some("Xweb"));
    assert_eq!(std::fs::read_to_string(&web).unwrap(), "external");

    open(app, &api);
    wait_until_or(
        app,
        |cx| editor(cx).is_some_and(|e| e.focused() == Some(true) && e.value() == Some("Xapi")),
        focus,
    );
    app.input("Y");
    // The reopened editor may keep its caret after the earlier "X".
    wait_until_or(
        app,
        |cx| editor_text(cx).is_some_and(|t| t == "YXapi" || t == "XYapi"),
        focus,
    );
    confirm(app);
    app.click("closing.go");
    wait_until_or(
        app,
        |cx| cx.cx.read(|cx| cx.windows().is_empty()),
        |cx| {
            format!(
                "windows={}, {}",
                cx.cx.read(|cx| cx.windows().len()),
                focus(cx)
            )
        },
    );
    assert_eq!(std::fs::read_to_string(api).unwrap(), "Xapi");
    assert_eq!(std::fs::read_to_string(web).unwrap(), "external");
}

#[gpui_kit::test]
fn closing_the_window_asks_and_saves_or_discards(outer: &mut TestAppContext) {
    let mut first = TestAppContext::single();
    let TestApp { mut cx, sb } = open_app(&mut first);
    let file = sb.path("notes.txt");
    std::fs::write(&file, "text").unwrap();
    open(&mut cx, &file);
    wait_until(&mut cx, |cx| editor_text(cx).as_deref() == Some("text"));
    act(&mut cx, "file.edit");
    cx.input("X");
    wait_until(&mut cx, |cx| changed(cx, &file));

    assert!(!cx.simulate_close());
    settle(&cx);
    assert!(cx.find("closing").is_some());
    cx.click("closing.cancel");
    settle(&cx);
    assert!(!cx.cx.read(|cx| cx.windows().is_empty()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "text");

    assert!(!cx.simulate_close());
    settle(&cx);
    cx.click("closing.main");
    wait_until(&mut cx, |cx| cx.cx.read(|cx| cx.windows().is_empty()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xtext");
    drop(cx);
    first.quit();

    let mut second = TestAppContext::single();
    let TestApp { mut cx, sb } = open_app(&mut second);
    let file = sb.path("discard.txt");
    std::fs::write(&file, "orig").unwrap();
    open(&mut cx, &file);
    wait_until(&mut cx, |cx| editor_text(cx).as_deref() == Some("orig"));
    act(&mut cx, "file.edit");
    cx.input("X");
    wait_until(&mut cx, |cx| changed(cx, &file));
    assert!(!cx.simulate_close());
    settle(&cx);
    cx.click("closing.go");
    wait_until(&mut cx, |cx| cx.cx.read(|cx| cx.windows().is_empty()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "orig");
    drop(cx);
    second.quit();

    let mut reopened = boot_app(outer, &sb);
    open_tool(&mut reopened);
    reopened.click(loose_id(&file));
    wait_until(&mut reopened, |cx| {
        editor_text(cx).as_deref() == Some("orig")
    });
    assert!(!changed(&mut reopened, &file));
}

#[gpui_kit::test]
fn an_unprompted_quit_keeps_drafts_across_restarts_and_save_or_discard_clears_them(
    outer: &mut TestAppContext,
) {
    let mut first = TestAppContext::single();
    let TestApp { mut cx, sb } = open_app_with(&mut first, |sb| {
        let r = repo(sb, "api");
        write(&r, [("a.txt", "repo text\n")]);
    });
    let repo_file = sb.path("repos").join("api").join("a.txt");
    let repo_dirty = |cx: &mut VisualTestContext| {
        cx.find("doc.file.a.txt")
            .and_then(|t| t.label().map(|l| l.ends_with(", not saved")))
            == Some(true)
    };
    open(&mut cx, &repo_file);
    wait_until(&mut cx, |cx| {
        editor_text(cx).as_deref() == Some("repo text\n")
    });
    act(&mut cx, "file.edit");
    cx.input("R");
    wait_until(&mut cx, repo_dirty);

    let loose = sb.path("notes.txt");
    std::fs::write(&loose, "loose text").unwrap();
    open(&mut cx, &loose);
    wait_until(&mut cx, |cx| {
        editor_text(cx).as_deref() == Some("loose text")
    });
    act(&mut cx, "file.edit");
    cx.input("L");
    wait_until(&mut cx, |cx| changed(cx, &loose));

    let scope = cx.workspace(|w, cx| w.view(cx).scope().id().clone());
    let loose_draft = scope.draft_key(loose.clone());
    let repo_draft = scope.draft_key(repo_file.clone());
    let data = &sb.state.data_dir;
    drop(cx);
    first.quit();
    assert_eq!(std::fs::read_to_string(&repo_file).unwrap(), "repo text\n");
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose text");
    assert_eq!(repo_draft.load(data).unwrap().text, "Rrepo text\n");
    assert_eq!(loose_draft.load(data).unwrap().text, "Lloose text");

    std::fs::write(&loose, "loose on disk").unwrap();
    let mut second = TestAppContext::single();
    let mut cx = boot_app(&mut second, &sb);
    open_tool(&mut cx);
    cx.click(loose_id(&loose));
    wait_until(&mut cx, |cx| {
        editor_text(cx).as_deref() == Some("Lloose text")
    });
    assert!(changed(&mut cx, &loose));
    assert!(cx.find("code.changed").is_some());
    cx.press("secondary-s");
    wait_until(&mut cx, |cx| {
        cx.activity(|a, _| {
            a.message()
                .as_ref()
                .is_some_and(|m| m.error && m.text.contains("changed on disk"))
        })
    });
    assert!(changed(&mut cx, &loose));
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "loose on disk");
    assert_eq!(loose_draft.load(data).unwrap().text, "Lloose text");
    cx.click("code.keep");
    wait_until(&mut cx, |cx| cx.find("code.changed").is_none());
    cx.press("secondary-s");
    wait_until(&mut cx, |cx| {
        !changed(cx, &loose) && loose_draft.load(data).is_none()
    });
    assert_eq!(std::fs::read_to_string(&loose).unwrap(), "Lloose text");

    cx.click("doc.file.a.txt");
    wait_until(&mut cx, |cx| {
        editor_text(cx).as_deref() == Some("Rrepo text\n")
    });
    assert!(repo_dirty(&mut cx));

    cx.cx.update(dock::quit);
    settle(&cx);
    assert!(cx.find("closing").is_some());
    cx.click("closing.go");
    wait_until(&mut cx, |_| repo_draft.load(data).is_none());
    assert!(!repo_dirty(&mut cx));
    assert_eq!(std::fs::read_to_string(&repo_file).unwrap(), "repo text\n");
    drop(cx);
    second.quit();

    let mut third = boot_app(outer, &sb);
    open_tool(&mut third);
    third.click("doc.file.a.txt");
    wait_until(&mut third, |cx| {
        editor_text(cx).as_deref() == Some("repo text\n")
    });
    assert!(!repo_dirty(&mut third));
    third.click(loose_id(&loose));
    wait_until(&mut third, |cx| {
        editor_text(cx).as_deref() == Some("Lloose text")
    });
    assert!(!changed(&mut third, &loose));
    assert_eq!(loose_draft.load(data), None);
    assert_eq!(repo_draft.load(data), None);
}

#[gpui_kit::test]
fn an_unprompted_window_close_keeps_drafts_for_the_next_window(outer: &mut TestAppContext) {
    let TestApp { mut cx, sb } = open_app(outer);
    let file = sb.path("host.txt");
    std::fs::write(&file, "before").unwrap();
    open(&mut cx, &file);
    wait_until(&mut cx, |cx| editor_text(cx).as_deref() == Some("before"));
    act(&mut cx, "file.edit");
    cx.input("X");
    wait_until(&mut cx, |cx| changed(cx, &file));

    cx.update(|w, _| w.remove_window());
    settle(&cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");

    let w = cx.cx.update(shell::open).unwrap();
    let mut next = VisualTestContext::from_window(w, &cx.cx);
    open_tool(&mut next);
    next.click(loose_id(&file));
    wait_until(&mut next, |cx| {
        editor_text(cx).as_deref() == Some("Xbefore")
    });
    assert!(changed(&mut next, &file));
}

#[gpui_kit::test]
fn explicit_quit_asks_about_live_chats_before_touching_unsaved_edits(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let file = opened(cx, "notes.txt", "before");
    act(cx, "file.edit");
    cx.input("X");
    wait_until(cx, |cx| changed(cx, &file));
    cx.update(|_, cx| {
        let talked = detached_app::chat::session("/x/api", 0, cx);
        talked.update(cx, |s, _| s.topic = Some("fix the login".into()));
    });

    cx.update(|_, cx| dock::quit(cx));
    settle(cx);
    assert!(cx.find("closing").is_some());
    cx.click("closing.cancel");
    settle(cx);
    assert!(cx.find("closing").is_none());
    assert!(changed(cx, &file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");

    cx.update(|_, cx| dock::quit(cx));
    settle(cx);
    assert!(cx.find("closing").is_some());
    cx.click("closing.go");
    settle(cx);
    assert!(cx.find("closing").is_some());
    cx.click("closing.main");
    wait_until(cx, |cx| !changed(cx, &file));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "Xbefore");
}

#[gpui_kit::test]
fn closing_second_editor_returns_keyboard_to_first_editor(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let first = cx.sb.path("first-editor.txt");
    let second = cx.sb.path("second-editor.txt");
    std::fs::write(&first, "first local test file").unwrap();
    std::fs::write(&second, "second local test file").unwrap();
    open(cx, &first);
    wait_until(cx, |cx| {
        editor_text(cx).as_deref() == Some("first local test file")
    });
    let doc = loose_id(&first);
    cx.update(|w, cx| w.double_click(doc, cx));
    act(cx, "file.edit");
    cx.click("viewer.code");
    assert_eq!(editor(cx).unwrap().focused(), Some(true));
    open(cx, &second);
    wait_until_or(
        cx,
        |cx| editor_text(cx).as_deref() == Some("second local test file"),
        focus,
    );
    assert_eq!(editor(cx).unwrap().focused(), Some(true));
    cx.press("secondary-w");
    wait_until_or(
        cx,
        |cx| editor_text(cx).as_deref() == Some("first local test file"),
        focus,
    );
    cx.input("typed after closing the neighboring editor");
    let first_editor = editor(cx).unwrap();
    assert!(
        first_editor
            .value()
            .is_some_and(|value| value.contains("typed after closing the neighboring editor"))
    );
}

#[gpui_kit::test]
fn closing_repository_file_tab_returns_keyboard_to_previous_editor(cx: &mut TestAppContext) {
    let mut root = PathBuf::new();
    let cx = &mut open_app_with(cx, |sb| {
        root = repo(sb, "editor-fixture");
        sb.commit_files(
            &root,
            "editor fixtures",
            [
                ("alpha.txt", "alpha contents"),
                ("beta.txt", "beta contents"),
            ],
        );
    });
    let open = |cx: &mut VisualTestContext, file: &str| {
        let loc = kernel::doc::Location {
            repo: root.display().to_string(),
            rev: None,
            path: file.to_owned(),
            line: None,
            doc: None,
        };
        cx.update(|_, cx| files::open(cx, loc));
    };
    open(cx, "alpha.txt");
    wait_until(cx, |cx| {
        editor_text(cx).as_deref() == Some("alpha contents")
    });
    cx.update(|w, cx| w.double_click("doc.file.alpha.txt", cx));
    act(cx, "file.edit");
    open(cx, "beta.txt");
    wait_until_or(
        cx,
        |cx| editor_text(cx).as_deref() == Some("beta contents"),
        focus,
    );
    assert_eq!(editor(cx).unwrap().focused(), Some(true));
    cx.press("secondary-w");
    wait_until_or(
        cx,
        |cx| editor_text(cx).as_deref() == Some("alpha contents"),
        focus,
    );
    cx.input("editing the previous repository file");
    assert!(
        editor_text(cx).is_some_and(|value| value.contains("editing the previous repository file"))
    );
    assert_eq!(
        std::fs::read_to_string(root.join("alpha.txt")).unwrap(),
        "alpha contents"
    );
}
