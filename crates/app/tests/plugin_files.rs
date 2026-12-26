//! UI tests for `[[files]]` plugins: gutter marks, runs, results, cancel, picker, private files.

use std::env::consts::EXE_SUFFIX;
use std::fs;
use std::path::Path;

mod form;

use crate::common::*;
use detached_core::plugins::{self, Scope};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{TestAppContext, VisualTestContext};
use kernel::doc::{Doc, Location};

fn install_fake_files(sb: &Sandbox, id: &str, name: &str, tag: &str, private: Option<&str>) {
    let bin = sb.path("bin");
    fs::create_dir_all(&bin).unwrap();
    let exe = bin.join(format!("fake-files{EXE_SUFFIX}"));
    if !exe.exists() {
        fs::copy(detached_core::testutil::fake_files(), &exe).unwrap();
    }
    let old = sb.state.env().path.clone();
    sb.state.env.write().unwrap().path =
        std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    let src = sb.path("src").join(id);
    fs::create_dir_all(&src).unwrap();
    let priv_line = private.map_or(String::new(), |p| format!("private = \"{p}\"\n"));
    let toml = format!(
        "detached = 3\nid = \"{id}\"\nname = \"{name}\"\n\
         [[files]]\nextensions = [\"demo\"]\nrun = [\"fake-files\", \"--tag\", \"{tag}\"]\n{priv_line}"
    );
    fs::write(src.join("plugin.toml"), toml).unwrap();
    let p = plugins::install(&sb.state, &src, &Scope::Global).unwrap();
    plugins::set_on(&sb.state, &p, true).unwrap();
    plugins::accept(&sb.state, &p).unwrap();
}

fn open_file(app: &mut TestApp, repo: &Path, path: &str) {
    let loc = Location {
        repo: repo.display().to_string(),
        rev: None,
        path: path.into(),
        line: Some(1),
        doc: None,
    };
    app.update(|_, cx| detached_app::files::open(cx, loc));
    settle(app);
}

fn label(cx: &mut VisualTestContext, id: &'static str) -> Option<String> {
    cx.find(id)?.label().map(str::to_owned)
}

fn wait_label(cx: &mut VisualTestContext, id: &'static str, text: &str) {
    wait_until(cx, |cx| label(cx, id).as_deref() == Some(text));
}

#[gpui_kit::test]
fn marks_run_result_tabs_and_cancel_on_screen(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(&r, [("req.demo", "run hello\nrun hang\nwarn careful\n")]);
        install_fake_files(sb, "demo", "Demo", "D", Some("Requests"));
    });
    let r = app.sb.path("repos").join("api");
    open_file(app, &r, "req.demo");

    wait_until(app, |cx| {
        cx.find("code.mark.1").is_some()
            && cx.find("code.mark.2").is_some()
            && cx.find("code.problem.3").is_some()
            && cx.find("plugin.env").is_some()
    });
    assert_eq!(app.find("code.mark.1").unwrap().label(), Some("D: hello"));

    // Click mark 1 -> result pane opens with title, tabs and Copy.
    app.click("code.mark.1");
    wait_label(app, "plugin.result.title", "D: hello");
    assert!(app.find("plugin.result.copy").is_some());
    assert!(app.find("plugin.result.tabs").is_some());

    // Switch to JSON and Table tabs.
    app.click("plugin.result.tab.1");
    wait_until(app, |cx| cx.find("plugin.result.part.1").is_some());
    app.click("plugin.result.tab.2");
    wait_until(app, |cx| cx.find("plugin.result.table.2").is_some());

    // Click mark 2 (`run hang`) -> Cancel appears and stops the run.
    app.click("code.mark.2");
    wait_until(app, |cx| cx.find("plugin.result.cancel").is_some());
    app.click("plugin.result.cancel");
    wait_until(app, |cx| cx.find("plugin.result.cancel").is_none());
    // The result of the first mark does not stand for the second.
    wait_label(app, "plugin.result.title", "Result");
    assert!(app.find("plugin.result.copy").is_none());
    choose(app, "plugin.result.mark", "D: hello");
    wait_label(app, "plugin.result.title", "D: hello");
}

#[gpui_kit::test]
fn a_tab_reused_for_another_file_leaves_the_marks_with_theirs(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let long = "word ".repeat(400);
        let demo = format!("run one\n# {long}\nrun two\n");
        write(
            &r,
            [("req.demo", demo), ("notes.txt", format!("{long}\nend\n"))],
        );
        install_fake_files(sb, "demo", "Demo", "D", None);
    });
    let r = app.sb.path("repos").join("api");
    let apart = |app: &mut TestApp| {
        let y = |app: &mut TestApp, n: u32| {
            let id = gpui_kit::SharedString::from(format!("code.mark.{n}"));
            app.find(id).unwrap().bounds().top()
        };
        y(app, 3) - y(app, 1)
    };
    let marked = |cx: &mut VisualTestContext| {
        cx.find("code.mark.1").is_some() && cx.find("code.mark.3").is_some()
    };
    open_file(app, &r, "req.demo");
    wait_until(app, marked);
    let lines = apart(app);
    assert!(lines < gpui_kit::px(80.), "code does not wrap: {lines:?}");

    open_file(app, &r, "notes.txt");
    wait_until(app, |cx| cx.find("code.mark.1").is_none());
    assert!(app.find("doc.file.req.demo").is_none(), "the tab is reused");
    open_file(app, &r, "req.demo");
    wait_until(app, marked);
    assert!(app.find("doc.file.notes.txt").is_none());
    assert_eq!(apart(app), lines);
}

#[gpui_kit::test]
fn an_edited_text_runs_the_mark_that_was_pressed(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(&r, [("req.demo", "run one\nrun two\n")]);
        install_fake_files(sb, "demo", "Demo", "D", None);
    });
    let r = app.sb.path("repos").join("api");
    open_file(app, &r, "req.demo");
    wait_label(app, "code.mark.1", "D: one");

    // The mark still stands at the first line until the plugin reads the text again.
    act(app, "file.edit");
    app.input("run new\n");
    assert_eq!(label(app, "code.mark.1").as_deref(), Some("D: one"));
    app.click("code.mark.1");
    wait_label(app, "plugin.result.title", "D: one");

    app.click("viewer.code");
    app.input("\nrun last");
    app.press("secondary-enter");
    wait_label(app, "plugin.result.title", "D: last");
}

#[gpui_kit::test]
fn two_plugins_ask_to_pick_once_and_change_from_menu(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(&r, [("pick.demo", "run one\n")]);
        install_fake_files(sb, "alpha", "Alpha", "A", None);
        install_fake_files(sb, "beta", "Beta", "B", None);
    });
    let r = app.sb.path("repos").join("api");
    open_file(app, &r, "pick.demo");

    wait_until(app, |cx| cx.find("plugin.pick").is_some());
    app.click("plugin.pick.alpha");
    wait_label(app, "code.mark.1", "A: one");

    // Switch to Beta through `Change…` in the file's menu.
    assert!(app.find("plugin.more").is_some());
    app.click("plugin.more");
    wait_until(app, |cx| cx.find("plugin.change").is_some());
    app.click("plugin.change");
    wait_until(app, |cx| cx.find("plugin.change.beta").is_some());
    app.click("plugin.change.beta");
    wait_label(app, "code.mark.1", "B: one");
}

#[gpui_kit::test]
fn private_files_stand_under_their_name_in_files_with_new(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        install_fake_files(sb, "demo", "Demo", "D", Some("Requests"));
    });
    act(app, "panel.project");
    if app.find("files.split").is_none() {
        act(app, "pane.maximize");
    }
    let find_line = |cx: &mut VisualTestContext, name: &str| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.try_find("tree.files")?;
            (0..30usize).find(|&i| {
                w.within("tree.files")
                    .try_find(("line", i))
                    .is_some_and(|e| e.label() == Some(name))
            })
        })
    };
    wait_until(app, |cx| find_line(cx, "Requests").is_some());
    let req_idx = find_line(app, "Requests").unwrap();
    app.update(|w, cx| w.within("tree.files").click(("line", req_idx), cx));
    settle(app);
    wait_until(app, |cx| find_line(cx, "New…").is_some());
    let new_idx = find_line(app, "New…").unwrap();
    app.update(|w, cx| w.within("tree.files").click(("line", new_idx), cx));
    settle(app);
    wait_until(app, |cx| cx.find("tree.private.name").is_some());
    app.input("users");
    app.click("tree.private.create");
    wait_until(app, |cx| {
        let Some(Doc::Loose(path)) = cx.workspace(|w, cx| w.view(cx).shown().cloned()) else {
            return false;
        };
        let tab = gpui_kit::SharedString::from(format!("doc.loose.{path}"));
        (cx.find(tab)).is_some_and(|e| e.label() == Some("users.demo"))
    });

    // A second one of that name does not empty the first.
    let new_idx = find_line(app, "New…").unwrap();
    app.update(|w, cx| w.within("tree.files").click(("line", new_idx), cx));
    wait_until(app, |cx| cx.find("tree.private.name").is_some());
    app.input("users");
    app.click("tree.private.create");
    wait_until(app, |cx| cx.find("tree.private.error").is_some());
}

#[gpui_kit::test]
fn typing_in_a_plugin_file_shows_words_and_a_plain_file_does_not(cx: &mut TestAppContext) {
    let app = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        write(&r, [("req.demo", ""), ("plain.txt", "")]);
        install_fake_files(sb, "demo", "Demo", "D", None);
    });
    let r = app.sb.path("repos").join("api");
    open_file(app, &r, "req.demo");
    wait_until(app, |cx| cx.find("plugin.env").is_some());

    // Typing `r` shows `run` with its `about`.
    app.click("viewer.code");
    app.input("r");
    wait_until(app, |cx| cx.find("code.words").is_some());
    let word = app.find(("code.word", 0_usize)).unwrap();
    assert_eq!(word.label(), Some("run"));
    assert_eq!(
        row_texts(app, ("code.word", 0_usize)),
        vec!["run", "Run a demo line"]
    );

    // Enter inserts `run ` once and closes the menu.
    app.press("enter");
    wait_until(app, |cx| cx.find("code.words").is_none());
    let text =
        |app: &mut TestApp| text_in(app, "viewer.code").and_then(|e| e.value().map(str::to_owned));
    assert_eq!(text(app).as_deref(), Some("run "));

    // Escape closes the menu and the next Enter makes a new line.
    app.input("r");
    wait_until(app, |cx| cx.find("code.words").is_some());
    app.press("escape");
    wait_until(app, |cx| cx.find("code.words").is_none());
    app.press("enter");
    assert_eq!(text(app).as_deref(), Some("run r\n"));

    // A file without a plugin shows no menu.
    open_file(app, &r, "plain.txt");
    wait_until(app, |cx| {
        cx.find("plugin.env").is_none()
            && text_in(cx, "viewer.code").is_some_and(|e| e.value() == Some(""))
    });
    app.click("viewer.code");
    app.input("r");
    settle(app);
    assert!(app.find("code.words").is_none());
    assert_eq!(text(app).as_deref(), Some("r"));
}
