use crate::common::*;
use detached_app::chat;
use detached_app::dock::{self, DocKind};
use detached_app::files::{self, DiffDoc, Side};
use detached_app::panel::{self, Shelf, ToolSpec};
use detached_app::terminal::Terminals;
use detached_app::{pages, settings, shell};
use gpui_kit::base::TestSupportExt;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyView, AnyWindowHandle, App, AppContext, Context, InteractiveElement, IntoElement,
    ParentElement, Render, TestAppContext, VisualTestContext, Window, div, point, px,
};
use std::path::Path;

use detached_app::actions;
use detached_core::api;
use gpui_kit::SharedString;
use gpui_kit::base::dock::{DockPlacement, PaneRef};
use kernel::calls::{Pipe, Scope};
use kernel::doc::{Doc, Location};
use kernel::workspace::Workspace;

/// A plain shell, so no rc file slows the test or changes the prompt.
fn plain_shell() {
    #[cfg(unix)]
    // SAFETY: every test of this file sets the same value before any shell starts.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh")
    };
}

const ANSWER: &str = if cfg!(windows) {
    "echo \"answer-$(6*7)\""
} else {
    "echo answer-$((6*7))"
};

/// Closes the window and opens another over the same app state, as a restart would.
fn reopen(cx: &mut VisualTestContext) -> AnyWindowHandle {
    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = app(cx, shell::open).unwrap();
    settle(cx);
    w
}

/// The app, without a window: the test's own may be closed.
fn app<R>(cx: &mut VisualTestContext, f: impl FnOnce(&mut gpui_kit::App) -> R) -> R {
    cx.cx.update(f)
}

fn in_window<R>(
    cx: &mut VisualTestContext,
    w: AnyWindowHandle,
    f: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App) -> R,
) -> R {
    cx.update_window(w, |_, window, cx| {
        window.render_frame(cx);
        f(window, cx)
    })
    .unwrap()
}

#[gpui_kit::test]
fn the_plus_of_a_half_opens_a_tool_or_a_terminal_there(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        for i in 0..11 {
            repo(sb, &format!("checkout-{i:02}"));
        }
    });
    run(cx, "pane.splitDown");
    let bottom = cx.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let mut last = None;
        area.read(cx)
            .layout(DockPlacement::Center)
            .unwrap()
            .root()
            .walk(&mut |node| {
                if matches!(node.kind(), PaneRef::Tabs { .. }) {
                    last = Some(node.id().as_u64() as usize);
                }
            });
        last.unwrap()
    });
    let pick = |cx: &mut VisualTestContext, tool: &'static str| {
        cx.update(|w, cx| w.within(("pane.new", bottom)).click("pane.new", cx));
        cx.click(tool);
        settle(cx);
    };
    let assert_in_bottom = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let area = dock::current_area(cx).unwrap();
            let area = area.read(cx);
            let shown = Workspace::get(cx).shown().unwrap();
            let (id, _) = dock::docs(area)
                .into_iter()
                .find(|(_, tab)| &tab.read(cx).doc == shown)
                .unwrap();
            let tree = area.layout(DockPlacement::Center).unwrap();
            let node = tree.find_panel_node(id).unwrap();
            assert_eq!(node.as_u64() as usize, bottom);
        });
    };
    for (tool, tab) in [
        ("checks", "tab.checks"),
        ("team", "tab.team"),
        ("council", "tab.council"),
        ("pipelines", "bottom.Pipelines"),
        ("processes", "bottom.Processes"),
        ("log", "bottom.Log"),
        ("docs", "tab.docs"),
        ("mrs", "tool.MRs"),
    ] {
        pick(cx, tool);
        assert!(cx.find(tab).is_some_and(|t| t.visible()), "{tab}");
        assert_in_bottom(cx);
        cx.update(|w, cx| {
            w.within(("pane.new", bottom)).click("pane.new", cx);
            w.render_frame(cx);
            let there = w.within(("menu", 0usize)).try_find(tool);
            assert!(there.is_none(), "{tool} is in the panel already");
        });
        cx.press("escape");
    }

    // Terminals live in the strip under the chat, not in the panel's tools menu.
    cx.update(|w, cx| {
        w.within(("pane.new", bottom)).click("pane.new", cx);
        w.render_frame(cx);
        assert!(w.within(("menu", 0usize)).try_find("terminal").is_none());
    });
    cx.press("escape");
}

#[gpui_kit::test]
fn the_palette_brings_a_tool_into_the_panel(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| drop(repo(sb, "only")));
    open_all(cx);
    for (title, kind) in [
        ("Council", "tool"),
        ("Log", "log"),
        ("Terminal", "terminal"),
    ] {
        run(cx, "action.find");
        cx.input(title);
        let row = (0usize..10)
            .map(|i| ("palette.row", i))
            .find(|&row| cx.find(row).is_some_and(|e| e.label() == Some(title)))
            .unwrap_or_else(|| panic!("no {title} in the palette"));
        cx.click(row);
        let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned()).unwrap();
        assert_eq!(shown.kind(), kind, "{title}");
        if kind == "terminal" {
            assert!(
                cx.find("terminal.strip").is_some(),
                "Terminal opens in strip"
            );
        } else {
            cx.update(|_, cx| {
                let area = dock::current_area(cx).unwrap();
                let docs = dock::docs(area.read(cx));
                assert!(docs.iter().any(|(_, tab)| tab.read(cx).doc == shown));
            });
        }
    }
}

#[gpui_kit::test]
fn councils_open_by_their_action(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| drop(repo(sb, "only")));
    open_all(cx);
    run(cx, "panel.council");
    assert!(cx.find("tab.council").is_some_and(|tab| tab.visible()));
}

#[gpui_kit::test]
fn a_terminal_opens_directly_for_a_single_checkout(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "only");
    });
    open_all(cx);
    cx.click("mission.terminal");
    settle(cx);
    assert!(cx.find("palette").is_none());
    assert!(cx.find("terminal.strip").is_some());
    let expected = cx.sb.path("repos/only").display().to_string();
    let shown = cx.workspace(|w, cx| w.view(cx).shown().cloned());
    assert!(matches!(shown, Some(Doc::Terminal { cwd, .. }) if cwd == expected));
}

#[gpui_kit::test]
fn a_tool_kept_in_every_mission_stands_in_the_next_one(cx: &mut TestAppContext) {
    let mut mission = String::new();
    let cx = &mut open_app_with(cx, |sb| {
        let root = repo(sb, "api");
        let tree = sb.path("topic");
        sb.git(
            &root,
            &["worktree", "add", "-b", "topic", tree.to_str().unwrap()],
        );
        let workspace = &sb.state.get_settings().workspaces[0].id;
        let trees = [tree.display().to_string()];
        mission = detached_core::sessions::adopt(&sb.state, workspace, "Topic", &trees)
            .unwrap()
            .id;
    });
    cx.simulate_resize(gpui_kit::size(px(1600.), px(900.)));
    let docs = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| dock::open("docs", w, cx));
        settle(cx);
    };
    docs(cx);
    let turn = |cx: &mut VisualTestContext, kept: bool| {
        cx.update(|w, cx| w.right_click("tab.docs", cx));
        settle(cx);
        assert_eq!(cx.find("tab.keep").unwrap().checked(), Some(kept));
        cx.click("tab.keep");
        settle(cx);
    };
    turn(cx, false);

    cx.click(gpui_kit::SharedString::from(format!(
        "sessions.row.{mission}"
    )));
    settle(cx);
    let there = cx.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let tabs = dock::docs(area.read(cx));
        tabs.iter().any(|(_, tab)| tab.read(cx).id() == "tab.docs")
    });
    assert!(there, "it stands in the next mission too");
    docs(cx);
    act(cx, "tab.close");
    assert!(cx.find("tab.docs").is_some(), "a kept tool stays");
    turn(cx, true);
    act(cx, "tab.close");
    assert!(cx.find("tab.docs").is_none());
}

struct Stub;

impl Render for Stub {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().id("stub.view").test_support().child("Stub")
    }
}

#[gpui_kit::test]
fn an_app_registered_by_a_test_alone_can_open_its_tab(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let stub = ToolSpec {
        name: "stub",
        id: "tab.stub",
        title: "Stub",
        icon: kit::basis::Icon::Plugin,
        shelf: Shelf::Add(99),
        action: None,
        badge: None,
        view: |_, cx| cx.new(|_| Stub).into(),
        shown: None,
        repo: None,
    };
    app(cx, |cx| panel::register_tool(cx, stub));

    let again = reopen(cx);
    in_window(cx, again, |w, cx| dock::open("stub", w, cx));
    settle(cx);
    in_window(cx, again, |w, _| {
        assert!(w.find("tab.stub").visible());
        assert!(w.find("stub.view").visible());
    });
}

struct StubDocs;

impl DocKind for StubDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| Stub).into()
    }

    fn id(&self, _: &Doc) -> gpui_kit::SharedString {
        "stub.doc".into()
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, _: &App) -> gpui_kit::SharedString {
        "Stub doc".into()
    }
}

#[gpui_kit::test]
fn a_doc_kind_registered_by_a_test_alone_gets_its_tab(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    app(cx, |cx| dock::register_doc(cx, "mr", StubDocs));
    let mr = Doc::Mr {
        repo: "/r".into(),
        number: 7,
    };
    cx.workspace(|w, cx| w.show(mr, cx));
    let tab = cx.find("stub.doc").unwrap();
    assert_eq!(tab.checked(), Some(true));
    assert_eq!(tab.label(), Some("Stub doc"));
    assert!(cx.find("stub.view").unwrap().visible());
}

fn diff(cx: &TestApp, path: &str) -> DiffDoc {
    DiffDoc {
        repo: cx.sb.repo("app").display().to_string(),
        path: path.into(),
        orig_path: None,
        left: Side::Head,
        right: Side::Worktree,
    }
}

fn show_diff(cx: &mut VisualTestContext, doc: &DiffDoc) {
    cx.update(|_, cx| files::show_diff(cx, doc.clone(), true));
    settle(cx);
}

#[gpui_kit::test]
fn files_share_the_preview_tab_until_one_is_kept_and_f7_steps_the_diff_on_screen(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    let (readme, notes) = (diff(cx, "README.md"), diff(cx, "notes.txt"));
    show_diff(cx, &readme);
    show_diff(cx, &notes);
    assert!(
        cx.find("doc.diff.README.md").is_none(),
        "the preview took the next diff"
    );
    show_diff(cx, &readme);
    cx.update(|w, cx| w.double_click("doc.diff.README.md", cx));
    settle(cx);
    show_diff(cx, &notes);
    assert!(cx.find("doc.diff.README.md").is_some(), "a kept tab stays");
    assert_eq!(cx.find("doc.diff.notes.txt").unwrap().checked(), Some(true));

    // The notes diff came last, so its keys were on top until the README tab came back.
    cx.click("doc.diff.README.md");
    show_diff(cx, &readme);
    wait_until(cx, |cx| diff_focused(cx) == Some(true));
    // Showing it again reloads it, and an F7 before the load lands is lost; press until it moves.
    wait_until(cx, |cx| {
        if current_line(cx) == "line 5 changed" {
            cx.press("f7");
        }
        current_line(cx) == "line 50 changed"
    });
}

#[gpui_kit::test]
fn open_documents_come_back_after_a_restart_and_close_on_their_button(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(solo.clone()), cx));
    let readme = diff(cx, "README.md");
    let (started, release) = detached_core::testutil::hold_file_read(&readme.repo, &readme.path);
    show_diff(cx, &readme);
    wait_until(cx, |_| started.try_recv().is_ok());
    run(cx, "action.find");
    let typing = cx.update(|w, cx| w.focused(cx).unwrap());
    // Complete the background diff load while the palette owns the keyboard.
    release.send(()).unwrap();
    wait_until(cx, |cx| diff_focused(cx).is_some());
    assert_eq!(
        cx.update(|w, cx| w.focused(cx)),
        Some(typing),
        "loading the diff must leave the keyboard in the palette"
    );
    cx.press("escape");
    cx.update(|_, cx| chat::new_chat(solo, cx));
    settle(cx);
    let again = reopen(cx);
    in_window(cx, again, enter_all);
    settle(cx);
    let tab = "doc.diff.README.md";
    in_window(cx, again, |w, _| {
        assert!(w.find("chat.composer").visible(), "the chat is back");
        assert!(w.find(tab).visible(), "the diff is back in the panel");
    });
    in_window(cx, again, |w, cx| w.within(tab).click("tab.close", cx));
    settle(cx);
    let left = in_window(cx, again, |w, _| w.try_find(tab).is_none());
    assert!(left, "closed");
}

fn file(repo: &Path, path: &str) -> Doc {
    Doc::File(Location {
        repo: repo.display().to_string(),
        rev: None,
        path: path.into(),
        line: None,
        doc: None,
    })
}

fn show(cx: &mut VisualTestContext, doc: Doc) {
    cx.workspace(|w, cx| w.show(doc, cx));
    settle(cx);
}

/// The chip of `category`: whether it is the one shown, and its count.
fn run(cx: &mut VisualTestContext, id: &str) {
    cx.update(|w, cx| actions::dispatch(w, cx, id));
    settle(cx);
}

/// Switches to workspace `name` and waits for its repos.
fn switch(cx: &mut VisualTestContext, name: &str) {
    let all = cx.settings(|s| s.workspaces.clone());
    let id = all.into_iter().find(|w| w.name == name).unwrap().id;
    let to = id.clone();
    cx.workspace(|w, cx| w.switch(to, cx));
    wait_until(cx, |cx| {
        cx.workspace(|w, cx| w.view(cx).id() == Some(id.as_str()))
    });
    settle(cx);
}

/// The layout's repos, and a workspace "Other" over `solo` alone.
fn two_workspaces(sb: &Sandbox) {
    layout(sb);
    let other = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
    api::add_folder(&sb.state, Some(other), sb.solo().display().to_string()).unwrap();
}

#[gpui_kit::test]
fn the_tab_steps_walk_the_open_files_while_one_is_in_sight(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let app = cx.sb.repo("app");
    show(cx, file(&app, "src/index.ts"));
    cx.update(|w, cx| w.double_click("doc.file.src/index.ts", cx));
    show(cx, file(&app, "src/old.ts"));
    let picked = |cx: &mut VisualTestContext, id: &'static str| cx.find(id).unwrap().selected();
    run(cx, "tabs.prev");
    assert_eq!(picked(cx, "doc.file.src/index.ts"), Some(true));
    run(cx, "tabs.next");
    assert_eq!(picked(cx, "doc.file.src/old.ts"), Some(true));
}

#[gpui_kit::test]
fn a_tab_moves_along_its_strip_by_keys(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    let app = cx.sb.repo("app");
    show(cx, file(&app, "src/index.ts"));
    cx.update(|w, cx| w.double_click("doc.file.src/index.ts", cx));
    show(cx, file(&app, "src/old.ts"));
    moves(cx, "doc.file.src/old.ts", "doc.file.src/index.ts");
    for tool in ["docs", "council"] {
        cx.update(|w, cx| dock::open(tool, w, cx));
        settle(cx);
    }
    moves(cx, "tab.council", "tab.docs");
}

/// The keys bring the tab in front before its neighbour at the left, and back.
fn moves(cx: &mut VisualTestContext, tab: &'static str, neighbour: &'static str) {
    let left = |cx: &mut VisualTestContext, id: &'static str| cx.find(id).unwrap().bounds().left();
    let first = |cx: &mut VisualTestContext| left(cx, tab) < left(cx, neighbour);
    assert!(!first(cx));
    run(cx, "tab.moveLeft");
    assert!(first(cx));
    run(cx, "tab.moveRight");
    assert!(!first(cx));
    assert_eq!(cx.find(tab).unwrap().selected(), Some(true));
}

#[gpui_kit::test]
fn an_open_file_is_dragged_along_its_strip(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    let app = cx.sb.repo("app");
    for path in FILES {
        keep(cx, &app, path);
    }
    assert_eq!(strip(cx), FILES);
    let [first, _, last] = FILES.map(|path| tab_of(cx, path).center());
    cx.update(|w, cx| w.drag(first, last, cx));
    settle(cx);
    assert_eq!(strip(cx), [FILES[1], FILES[2], FILES[0]]);
    assert_eq!(cx.find(tab_id(FILES[0])).unwrap().selected(), Some(true));

    let from = tab_of(cx, FILES[0]).center();
    cx.update(|w, cx| w.drag(from, first, cx));
    settle(cx);
    assert_eq!(strip(cx), FILES);

    // A click that slips a few pixels is still a click.
    let from = tab_of(cx, FILES[1]).center();
    cx.update(|w, cx| w.drag(from, from + point(px(3.), px(0.)), cx));
    settle(cx);
    assert_eq!(strip(cx), FILES);
    assert_eq!(cx.find(tab_id(FILES[1])).unwrap().selected(), Some(true));
}

#[gpui_kit::test]
fn a_file_on_the_page_of_a_repository_moves_among_the_files_of_that_repository(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, layout);
    let [app, lib] = ["app", "lib"].map(|name| cx.sb.repo(name));
    keep(cx, &app, FILES[0]);
    keep(cx, &lib, "feature.txt");
    keep(cx, &app, FILES[1]);
    let page = app.display().to_string();
    cx.update(|w, cx| detached_app::repos::open_tab(&page, "files", w, cx));
    settle(cx);
    assert_eq!(strip(cx), FILES[..2]);
    cx.click(tab_id(FILES[1]));
    run(cx, "tab.moveLeft");
    assert_eq!(strip(cx), [FILES[1], FILES[0]]);
    run(cx, "tabs.next");
    assert_eq!(cx.find(tab_id(FILES[0])).unwrap().selected(), Some(true));
}

const FILES: [&str; 3] = ["src/index.ts", "src/new.ts", "notes.txt"];

fn keep(cx: &mut VisualTestContext, repo: &Path, path: &str) {
    show(cx, file(repo, path));
    cx.update(|w, cx| w.double_click(tab_id(path), cx));
    settle(cx);
}

fn tab_id(path: &str) -> SharedString {
    format!("doc.file.{path}").into()
}

fn tab_of(cx: &mut VisualTestContext, path: &str) -> gpui_kit::Bounds<gpui_kit::Pixels> {
    cx.find(tab_id(path)).unwrap().bounds()
}

/// The open files in sight, from the left.
fn strip(cx: &mut VisualTestContext) -> Vec<&'static str> {
    let mut seen: Vec<_> = (FILES.into_iter())
        .filter_map(|path| Some((cx.find(tab_id(path))?.bounds().left(), path)))
        .collect();
    seen.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    seen.into_iter().map(|(_, path)| path).collect()
}

#[gpui_kit::test]
fn a_click_that_slips_a_few_pixels_still_selects_the_tab(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let old = diff(cx, "src/new.ts");
    show_diff(cx, &old);
    cx.update(|w, cx| w.double_click("doc.diff.src/new.ts", cx));
    let readme = diff(cx, "README.md");
    show_diff(cx, &readme);
    let tab = cx.find("doc.diff.src/new.ts").unwrap().bounds();
    // Off its right edge into the gap before the next tab, where nothing takes the drop.
    let from = point(tab.right() - px(1.), tab.center().y);
    cx.update(|w, cx| w.drag(from, from + point(px(3.), px(0.)), cx));
    settle(cx);
    assert_eq!(
        cx.find("doc.diff.src/new.ts").unwrap().checked(),
        Some(true)
    );
}

#[gpui_kit::test]
fn the_active_tab_is_a_quiet_fill_without_an_outline(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    run(cx, "pane.splitDown");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let quads = w.painted_quads();
        for id in ["doc.session-overview", "doc.new-tab"] {
            let tab = w.find(id);
            assert_eq!(tab.checked(), Some(true), "{id} stays selected");
            let bounds = tab.bounds().scale(w.scale_factor());
            let outlined = quads.iter().any(|q| {
                q.border_widths.top.as_f32() > 0.
                    && (q.bounds.left() - bounds.left()).as_f32().abs() < 1.
                    && (q.bounds.top() - bounds.top()).as_f32().abs() < 1.
                    && (q.bounds.right() - bounds.right()).as_f32().abs() < 1.
                    && (q.bounds.bottom() - bounds.bottom()).as_f32().abs() < 1.
            });
            assert!(!outlined, "{id} has no outline");
        }
    });
}

#[gpui_kit::test]
fn a_workspace_switch_hides_its_tabs_shows_the_other_s_and_a_restart_keeps_both(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, two_workspaces);
    let (app, solo) = (cx.sb.repo("app"), cx.sb.solo());
    show(cx, file(&app, "README.md"));
    switch(cx, "Other");
    assert!(cx.find("doc.file.README.md").is_none());
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::SessionOverview)
    );
    show(cx, file(&solo, "README.md"));
    switch(cx, "Default");
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(file(&app, "README.md"))
    );
    let again = reopen(cx);
    in_window(cx, again, enter_all);
    settle(cx);
    assert!(in_window(cx, again, |w, _| w
        .try_find("doc.file.README.md")
        .is_some()));
}

#[gpui_kit::test]
fn a_host_with_the_same_workspace_id_has_its_own_tabs(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, layout);
    let local_doc = file(&cx.sb.repo("app"), "README.md");
    show(cx, local_doc.clone());
    let local_area = app(cx, |cx| dock::current_area(cx).unwrap());
    let (local, remote) = cx.workspace(|w, cx| {
        let local = w.view(cx).local_id().clone();
        let scope = Scope::remote("home".into(), local.workspace.clone(), || async {
            Ok(Pipe::pair().0)
        });
        let remote = scope.id().clone();
        w.project(scope, vec![], Default::default(), vec![], cx);
        w.switch_scope(&remote, cx);
        (local, remote)
    });
    settle(cx);
    assert!(cx.find("doc.file.README.md").is_none());
    let host_area = app(cx, |cx| dock::current_area(cx).unwrap());
    assert_ne!(host_area, local_area);
    show(cx, Doc::NewTab);
    cx.workspace(|w, cx| w.switch_scope(&local, cx));
    settle(cx);
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(local_doc)
    );
    assert_eq!(app(cx, |cx| dock::current_area(cx)), Some(local_area));
    cx.workspace(|w, cx| w.switch_scope(&remote, cx));
    settle(cx);
    assert_eq!(
        cx.workspace(|w, cx| w.view(cx).shown().cloned()),
        Some(Doc::NewTab)
    );
    assert_eq!(app(cx, |cx| dock::current_area(cx)), Some(host_area));
}

#[gpui_kit::test]
fn a_file_of_a_project_in_two_workspaces_gets_a_tab_in_each(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, two_workspaces);
    let readme = file(&cx.sb.solo(), "README.md");
    show(cx, readme.clone());
    switch(cx, "Other");
    assert!(cx.find("doc.file.README.md").is_none());
    show(cx, readme);
    assert!(cx.find("doc.file.README.md").is_some());
    switch(cx, "Default");
    assert!(cx.find("doc.file.README.md").is_some());
}

#[gpui_kit::test]
fn every_registered_kind_has_a_registered_category(cx: &mut TestAppContext) {
    let cx = &mut open_app(cx);
    let at = |path: &str| Location {
        repo: "/r".into(),
        rev: None,
        path: path.into(),
        line: None,
        doc: None,
    };
    let docs = [
        Doc::File(at("a.ts")),
        Doc::File(at("a.md")),
        Doc::Diff(DiffDoc {
            repo: "/r".into(),
            path: "a".into(),
            orig_path: None,
            left: Side::Head,
            right: Side::Worktree,
        }),
        Doc::Mr {
            repo: "/r".into(),
            number: 1,
        },
        Doc::Job {
            repo: "/r".into(),
            project: detached_core::types::Project {
                host: "h".into(),
                path: "p".into(),
            },
            pipeline: None,
            id: 1,
            name: "j".into(),
        },
        Doc::Chat {
            repo: "/r".into(),
            n: 0,
        },
        Doc::Terminal {
            id: 1,
            cwd: "/r".into(),
            title: None,
            hosted: None,
        },
        Doc::Council {
            repo: "/r".into(),
            task: "t".into(),
            round: "01".into(),
        },
        Doc::CouncilTask {
            repo: "/r".into(),
            task: "t".into(),
        },
        Doc::CouncilStats { repo: "/r".into() },
        Doc::Log { repo: "/r".into() },
        Doc::Process { repo: "/r".into() },
        Doc::Tool {
            name: "events".into(),
            tab: "bottom.Events".into(),
        },
        Doc::SessionOverview,
        Doc::NewTab,
        Doc::PastChat {
            repo: "/r".into(),
            provider: "claude".into(),
            id: "id".into(),
            title: "title".into(),
        },
        Doc::Loose("/r/notes.md".into()),
        Doc::Plugin {
            workspace: "test".into(),
            plugin: "tools".into(),
            tab: "table".into(),
            cwd: "/r".into(),
        },
        Doc::ExternalDoc {
            workspace: "test".into(),
            provider: "wiki".into(),
            id: "doc_1".into(),
            title: "Guide".into(),
        },
    ];
    cx.update(|_, cx| {
        let known = ["docs", "chats", "code"];
        for kind in Doc::KINDS {
            assert!(docs.iter().any(|d| d.kind() == kind), "{kind} has a sample");
        }
        for d in &docs {
            let kind = dock::doc_kind(d.kind(), cx).unwrap();
            assert!(known.contains(&kind.category(d)), "{}", d.kind());
        }
        assert_eq!(
            dock::doc_kind("file", cx).unwrap().category(&docs[1]),
            "docs"
        );
        assert_eq!(
            dock::doc_kind("chat", cx).unwrap().category(&docs[5]),
            "chats"
        );
    });
}

/// Counts its views' removals; its docs are Code's.
struct Counted(std::rc::Rc<std::cell::Cell<usize>>);

impl DocKind for Counted {
    fn category(&self, _: &Doc) -> &'static str {
        "code"
    }

    fn view(&self, _: &mut Doc, _: bool, _: &mut Window, cx: &mut App) -> AnyView {
        cx.new(|_| Stub).into()
    }

    fn id(&self, _: &Doc) -> gpui_kit::SharedString {
        "counted.doc".into()
    }

    fn title(&self, _: &Doc, _: Option<&AnyView>, _: &App) -> gpui_kit::SharedString {
        "Counted".into()
    }

    fn removed(&self, _: &AnyView, _: &mut Window, _: &mut App) {
        self.0.set(self.0.get() + 1);
    }
}

#[gpui_kit::test]
fn no_switch_removes_a_tab_and_its_view_is_the_same_after(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, two_workspaces);
    let removed = std::rc::Rc::new(std::cell::Cell::new(0));
    let n = removed.clone();
    app(cx, |cx| dock::register_doc(cx, "mr", Counted(n)));
    show(
        cx,
        Doc::Mr {
            repo: "/r".into(),
            number: 7,
        },
    );
    let view = |cx: &mut VisualTestContext| cx.find("stub.view").map(|e| e.bounds());
    assert!(view(cx).is_some());
    switch(cx, "Other");
    switch(cx, "Default");
    assert!(view(cx).is_some());
    assert_eq!(removed.get(), 0);
}

#[gpui_kit::test]
fn a_docked_terminal_lives_on_across_workspace_switches(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, two_workspaces);
    cx.update(|w, cx| dock::open("terminal", w, cx));
    settle(cx);
    cx.input(ANSWER);
    cx.press("enter");
    let answered = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            (0usize..)
                .map_while(|i| w.try_find(("terminal.row", i)))
                .any(|e| e.label().is_some_and(|l| l.trim() == "answer-42"))
        })
    };
    wait_until(cx, answered);
    let docked = cx.update(|_, cx| Terminals::global(cx).read(cx).docked.clone());
    assert_eq!(docked.len(), 1);

    switch(cx, "Other");
    assert!(cx.find("terminal.strip").is_none());
    switch(cx, "Default");
    assert!(cx.find("terminal.strip").is_some());
    assert!(answered(cx), "the same screen");
    let now = cx.update(|_, cx| Terminals::global(cx).read(cx).docked.clone());
    assert_eq!(now, docked, "the same shell");

    cx.click(("terminal.row", 0usize));

    cx.click(("terminal.row", 0usize));
    cx.input("exit");
    cx.press("enter");
    wait_until(cx, |cx| {
        cx.update(|_, cx| Terminals::global(cx).read(cx).docked.is_empty())
    });
    assert!(
        cx.find("terminal.strip").is_none(),
        "its exit closes the strip"
    );
}

#[gpui_kit::test]
fn another_workspace_leaves_the_page_of_a_repository_it_does_not_have(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, two_workspaces);
    let app = cx.sb.repo("app").display().to_string();
    let request = pages::Page::of(pages::MERGE_REQUEST, format!("7 {app}"));
    cx.update(|w, cx| {
        pages::open(pages::HISTORY, w, cx);
        detached_app::repos::open(&app, w, cx);
        pages::open_page(request.clone(), w, cx);
        pages::open(pages::TODAY, w, cx);
        detached_app::repos::open(&app, w, cx);
    });
    wait_until(cx, |cx| cx.find("repository.tabs").is_some());
    switch(cx, "Other");
    wait_until(cx, |cx| cx.find("repository.tabs").is_none());
    assert!(cx.update(|w, cx| pages::is_open(pages::REPOSITORIES, w, cx)));
    let back = |cx: &mut VisualTestContext| cx.update(|w, cx| pages::step(false, w, cx));
    while back(cx) {
        settle(cx);
        assert!(cx.find("repository.tabs").is_none());
        assert!(!cx.update(|w, cx| pages::is_open(pages::MERGE_REQUEST, w, cx)));
    }

    switch(cx, "Default");
    cx.update(|w, cx| pages::open_page(request, w, cx));
    switch(cx, "Other");
    wait_until(cx, |cx| {
        cx.update(|w, cx| pages::is_open(pages::MERGE_REQUESTS, w, cx))
    });
}

#[gpui_kit::test]
fn a_workspace_with_a_docked_terminal_is_not_deleted_and_otherwise_its_tabs_go(
    cx: &mut TestAppContext,
) {
    plain_shell();
    let cx = &mut open_app_with(cx, two_workspaces);
    switch(cx, "Other");
    cx.press("secondary-t");
    wait_until(cx, |cx| {
        cx.update(|_, cx| !Terminals::global(cx).read(cx).docked.is_empty())
    });
    let solo = cx.sb.solo();
    show(cx, file(&solo, "README.md"));
    switch(cx, "Default");
    let all = cx.settings(|s| s.workspaces.clone());
    let other = all.into_iter().find(|w| w.name == "Other").unwrap().id;
    let terms = cx.update(|_, cx| {
        let tabs = dock::tabs_of(&other, cx);
        tabs.iter()
            .filter(|t| t.read(cx).doc.kind() == "terminal")
            .count()
    });
    assert_eq!(terms, 1);
    in_place(cx, "Other", "Delete…");
    cx.click("places.delete.go");
    settle(cx);
    assert!(cx.settings(|s| s.workspaces.iter().any(|w| w.name == "Other")));
    let said = cx.activity(|a, _| a.message()).map(|m| m.text);
    assert!(said.is_some_and(|t| t.starts_with("Close its terminals first")));
    cx.press("escape");

    // Settings asks the same and refuses the same.
    let delete = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| settings::open(cx, "workspace"));
        wait_until(cx, |cx| {
            cx.find(("settings.workspace.row", 1usize)).is_some()
        });
        cx.update(|w, cx| {
            let row = ("settings.workspace.row", 1usize);
            w.within(row).click("delete", cx)
        });
        wait_until(cx, |cx| cx.find("places.delete.go").is_some());
    };
    for button in ["places.delete.go", "places.delete.cancel"] {
        delete(cx);
        cx.click(button);
        settle(cx);
        assert!(cx.settings(|s| s.workspaces.iter().any(|w| w.name == "Other")));
        assert!(cx.find("places.delete.go").is_none());
        assert!(cx.find("settings.workspace").is_some());
    }
    cx.press("escape");

    switch(cx, "Other");
    close_terminal(cx);
    settle(cx);
    switch(cx, "Default");
    delete(cx);
    cx.click("places.delete.go");
    wait_until(cx, |cx| {
        cx.settings(|s| s.workspaces.len() == 1)
            && cx.update(|_, cx| dock::tabs_of(&other, cx).is_empty())
    });
    let again = reopen(cx);
    let kinds = in_window(cx, again, |_, cx| {
        let tabs = dock::current_area(cx).map(|a| dock::docs(a.read(cx)));
        let tabs = tabs.unwrap_or_default().into_iter();
        tabs.map(|(_, t)| t.read(cx).doc.kind()).collect::<Vec<_>>()
    });
    assert!(!kinds.contains(&"terminal"), "{kinds:?}");
}

#[gpui_kit::test]
fn dropping_a_terminal_tab_on_the_bottom_zone_splits_and_releasing_outside_keeps_it(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| drop(repo(sb, "only")));
    cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    open_all(cx);
    cx.update(|w, cx| dock::open("docs", w, cx));
    settle(cx);
    let tab = SharedString::from("tab.docs");
    let pane_id = cx.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let mut node = None;
        area.read(cx)
            .layout(DockPlacement::Center)
            .unwrap()
            .root()
            .walk(&mut |n| {
                if matches!(n.kind(), PaneRef::Tabs { .. }) {
                    node = Some(n.id().as_u64() as usize);
                }
            });
        node.unwrap()
    });
    let pane = cx.find(("pane.body", pane_id)).unwrap().bounds();
    let rail = cx.find("rail").unwrap().bounds().center();
    let tab_bounds = cx.find(tab.clone()).unwrap().bounds();
    let from = point(tab_bounds.left() + px(4.), tab_bounds.center().y);
    cx.update(|w, cx| w.drag(from, rail, cx));
    settle(cx);
    assert_eq!(
        cx.find(tab.clone()).unwrap().bounds().top(),
        cx.find("doc.session-overview").unwrap().bounds().top(),
        "releasing over the rail keeps the tab in its pane"
    );

    let bottom_zone = point(pane.center().x, pane.bottom() - px(24.));
    cx.update(|w, cx| w.drag(from, bottom_zone, cx));
    settle(cx);
    assert!(
        cx.find(tab).unwrap().bounds().top()
            > cx.find("doc.session-overview").unwrap().bounds().bottom(),
        "dropping on the bottom zone splits the pane below"
    );
}

#[gpui_kit::test]
fn the_menu_of_an_open_file_copies_its_path_and_closes_the_others(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "only");
        sb.commit_files(&r, "files", [("a.txt", "alpha\n"), ("b.txt", "beta\n")]);
    });
    let root = cx.sb.root().join("repos/only");
    for name in ["a.txt", "b.txt"] {
        cx.workspace(|w, cx| {
            let scope = w.view(cx).scope().id().clone();
            let session = w.view(cx).session_id().to_owned();
            w.show_in_scope(scope, session, file(&root, name), true, cx);
        });
        settle(cx);
    }
    cx.update(|w, cx| w.right_click("doc.file.a.txt", cx));
    settle(cx);
    cx.click("copy-full-path");
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(
        copied.as_deref(),
        Some(root.join("a.txt").to_string_lossy().as_ref())
    );
    cx.update(|w, cx| w.right_click("doc.file.a.txt", cx));
    settle(cx);
    cx.click("close-others");
    assert!(cx.find("doc.file.a.txt").is_some());
    assert!(cx.find("doc.file.b.txt").is_none());
}

#[gpui_kit::test]
fn strip_at_panel_least_width_keeps_standing_tabs_with_four_opened_tabs(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "only");
        sb.commit_files(
            &r,
            "files",
            [
                ("alpha.txt", "a\n"),
                ("beta.txt", "b\n"),
                ("gamma.txt", "g\n"),
                ("delta.txt", "d\n"),
            ],
        );
    });
    let root = cx.sb.root().join("repos/only");
    open_all(cx);
    cx.update(|_, cx| chat::new_chat(root.display().to_string(), cx));
    settle(cx);
    // Menu (250) + margins (10) + chat least (420) + panel least (400) = 1080.
    cx.simulate_resize(gpui_kit::size(px(1084.), px(900.)));
    settle(cx);
    for name in ["alpha.txt", "beta.txt", "gamma.txt", "delta.txt"] {
        let doc = Doc::Diff(DiffDoc {
            repo: root.display().to_string(),
            path: name.into(),
            orig_path: None,
            left: Side::Head,
            right: Side::Worktree,
        });
        cx.workspace(|w, cx| {
            let scope = w.view(cx).scope().id().clone();
            let session = w.view(cx).session_id().to_owned();
            w.show_in_scope(scope, session, doc, true, cx);
        });
        settle(cx);
    }
    let pane_id = cx.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        let mut node = None;
        area.read(cx)
            .layout(DockPlacement::Center)
            .unwrap()
            .root()
            .walk(&mut |n| {
                if matches!(n.kind(), PaneRef::Tabs { .. }) {
                    node = Some(n.id().as_u64() as usize);
                }
            });
        node.unwrap()
    });
    wait_until_or(
        cx,
        |cx| cx.find(("tabs.more", pane_id)).is_some(),
        |cx| {
            let panel = cx.find("mission.panel.sheet").map(|e| e.bounds());
            let tabs = cx.update(|_, cx| {
                dock::current_area(cx)
                    .map(|a| {
                        dock::docs(a.read(cx))
                            .into_iter()
                            .map(|(_, t)| t.read(cx).id().to_string())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            });
            format!("pane={pane_id} panel={panel:?} tabs={tabs:?}")
        },
    );
    assert!(
        cx.find("mission.panel.sheet").unwrap().bounds().size.width <= px(410.),
        "panel is at its least width"
    );
    // Standing tabs never leave the strip and carry tips when iconified.
    for standing in ["doc.session-overview", "tool.Changes", "tool.Project"] {
        let tab = cx
            .find(standing)
            .unwrap_or_else(|| panic!("missing {standing}"));
        assert!(tab.visible(), "{standing} should stay visible");
        assert!(
            tab.description().is_some_and(|d| !d.is_empty()),
            "{standing} should have a tip"
        );
    }
    assert!(
        cx.find("doc.diff.delta.txt").is_some_and(|t| t.visible()),
        "active opened tab stays visible"
    );
    // Overflow menu contains only opened tabs, never standing ones.
    cx.click(("tabs.more", pane_id));
    settle(cx);
    let mut hidden_labels = Vec::new();
    for i in 0usize..10 {
        let Some(item) = cx.find(("tabs.hidden", i)) else {
            break;
        };
        if let Some(l) = item.label() {
            hidden_labels.push(l.to_owned());
        }
    }
    assert!(!hidden_labels.is_empty());
    for standing_name in ["Checkouts", "Mission", "Changes", "Files"] {
        assert!(
            !hidden_labels.iter().any(|l| l == standing_name),
            "standing tab {standing_name} must not overflow: {hidden_labels:?}"
        );
    }
}

#[gpui_kit::test]
fn a_file_widens_the_panel_remembers_list_and_file_widths_apart_and_restores_on_close(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "api");
        sb.commit_files(&r, "init", [("a.rs", "fn a() {}\n")]);
    });
    cx.simulate_resize(gpui_kit::size(px(1400.), px(900.)));
    let root = cx.sb.path("repos/api");
    open_all(cx);
    cx.update(|_, cx| chat::new_chat(root.display().to_string(), cx));
    settle(cx);
    let panel_w =
        |cx: &mut VisualTestContext| cx.find("mission.panel.sheet").unwrap().bounds().size.width;
    let drag_panel = |cx: &mut VisualTestContext, dx: f32| {
        let edge = cx.find("mission.panel.sheet").unwrap().bounds();
        let from = point(edge.left(), edge.center().y);
        cx.update(|w, cx| w.drag(from, from + point(px(dx), px(0.)), cx));
        settle(cx);
    };

    let list_initial = panel_w(cx);
    drag_panel(cx, -50.);
    let list_saved = panel_w(cx);
    assert!(list_saved > list_initial + px(40.));

    show(cx, file(&root, "a.rs"));
    let file_initial = panel_w(cx);
    assert!(
        file_initial > list_saved + px(150.),
        "file widens panel to ~2/3: {list_saved:?} -> {file_initial:?}"
    );
    drag_panel(cx, 60.);
    let file_saved = panel_w(cx);
    assert!(file_saved < file_initial - px(40.));

    cx.update(|w, cx| w.within("files.tabs").click(("close", 0usize), cx));
    settle(cx);
    assert!((panel_w(cx) - list_saved).abs() <= px(2.));

    show(cx, file(&root, "a.rs"));
    assert!((panel_w(cx) - file_saved).abs() <= px(2.));

    let again = reopen(cx);
    in_window(cx, again, |w, cx| {
        enter_all(w, cx);
    });
    settle(cx);
    let after_restart = in_window(cx, again, |w, _| {
        w.find("mission.panel.sheet").bounds().size.width
    });
    assert!((after_restart - file_saved).abs() <= px(2.));
    in_window(cx, again, |w, cx| {
        w.within("files.tabs").click(("close", 0usize), cx);
    });
    settle(cx);
    let list_after = in_window(cx, again, |w, _| {
        w.find("mission.panel.sheet").bounds().size.width
    });
    assert!((list_after - list_saved).abs() <= px(2.));
}

#[gpui_kit::test]
fn a_file_takes_the_whole_page_in_a_narrow_window_and_back_or_esc_returns_to_chat(
    cx: &mut TestAppContext,
) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "api");
        sb.commit_files(&r, "init", [("a.rs", "fn a() {}\n")]);
    });
    // Room = 1100 - 250 - 10 = 840: chat (420) + list (400) fits; chat (420) + wide (520) does not.
    cx.simulate_resize(gpui_kit::size(px(1100.), px(800.)));
    let root = cx.sb.path("repos/api");
    open_all(cx);
    cx.update(|_, cx| chat::new_chat(root.display().to_string(), cx));
    settle(cx);
    assert!(cx.find("mission.chat").is_some());
    assert!(cx.find("mission.panel.sheet").is_some());

    show(cx, file(&root, "a.rs"));
    assert!(cx.find("mission.chat").is_none());
    let back = cx.find("mission.toChat").unwrap();
    assert_eq!(back.label(), Some("Back to the chat"));
    cx.click("mission.toChat");
    assert!(cx.find("mission.chat").is_some());

    show(cx, file(&root, "a.rs"));
    assert!(cx.find("mission.chat").is_none());
    // A file takes the keyboard once it is read.
    wait_until(cx, |cx| cx.find("viewer.code").is_some());
    run(cx, "panel.project");
    wait_until(cx, |cx| cx.find("tree.files").is_some());
    cx.press("escape");
    assert!(cx.find("mission.chat").is_some());
}

#[gpui_kit::test]
fn the_keys_widen_the_panel_from_the_width_it_has(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        claude(sb, &detached_core::testutil::claude::fake());
        let r = repo(sb, "api");
        sb.commit_files(&r, "init", [("a.rs", "fn a() {}\n")]);
    });
    cx.simulate_resize(gpui_kit::size(px(1700.), px(900.)));
    let root = cx.sb.path("repos/api");
    open_all(cx);
    cx.update(|_, cx| chat::new_chat(root.display().to_string(), cx));
    settle(cx);
    show(cx, file(&root, "a.rs"));
    wait_until(cx, |cx| cx.find("viewer.code").is_some());
    let width =
        |cx: &mut VisualTestContext| cx.find("mission.panel.sheet").unwrap().bounds().size.width;
    let before = width(cx);
    run(cx, "pane.resizeLeft");
    let wider = width(cx);
    assert!(wider > before + px(20.), "{before:?} -> {wider:?}");
    run(cx, "pane.resizeRight");
    assert!((width(cx) - before).abs() <= px(2.));

    // The chat is in sight, so Esc in the tree leaves the keyboard there.
    run(cx, "panel.project");
    wait_until(cx, |cx| cx.find("tree.files").is_some());
    let focus = cx.update(|w, cx| w.focused(cx));
    cx.press("escape");
    assert!(cx.update(|w, cx| w.focused(cx)) == focus);
}

#[gpui_kit::test]
fn terminals_saved_in_the_panel_by_0_11_0_migrate_to_the_terminal_strip(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let key = format!("session.{ws}.main.layout");
        let mut dock: serde_json::Value =
            serde_json::from_str(include_str!("fixtures/dock-0.5.0.json")).unwrap();
        dock["center"]["children"][0]["children"] = serde_json::json!([
            {"panel_name": "doc", "children": [], "info": {"panel": {
                "doc": {"Terminal": {"id": 0, "cwd": r.display().to_string(), "title": "old-shell"}},
                "keep": true, "workspace": ws, "session": "main"
            }}},
            {"panel_name": "doc", "children": [], "info": {"panel": {
                "doc": {"Terminal": {"id": 0, "cwd": r.display().to_string()}},
                "keep": true, "workspace": ws, "session": "main"
            }}}
        ]);
        dock["center"]["children"][0]["info"]["tabs"]["active_index"] = serde_json::json!(0);
        write(
            &sb.state.config_dir,
            [(
                "ui.json",
                serde_json::json!({&key: {"dock": dock, "focus": 0}}).to_string(),
            )],
        );
    });
    open_all(cx);
    wait_until(cx, |cx| {
        cx.find("terminal.strip").is_some() && cx.find("terminal").is_some()
    });
    let panel_has_terminal = cx.update(|_, cx| {
        let area = dock::current_area(cx).unwrap();
        dock::docs(area.read(cx))
            .into_iter()
            .any(|(_, tab)| matches!(tab.read(cx).doc, Doc::Terminal { .. }))
    });
    assert!(!panel_has_terminal, "migrated out of the panel");
    let names = cx.update(|w, cx| {
        w.render_frame(cx);
        let tabs = w
            .within("terminal.tabs")
            .find_all_by_role(gpui_kit::Role::Tab);
        tabs.iter()
            .map(|t| t.label().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["old-shell", "api"]);
}
