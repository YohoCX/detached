use crate::common::*;
use detached_app::terminal::{Session, Terminals};
use gpui_kit::base::test_support::snapshots;
use gpui_kit::test::{ElementSnapshot, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext, Modifiers, SharedString, TestAppContext, VisualTestContext, point,
};
use kernel::doc::Doc;

const fn os(unix: &'static str, windows: &'static str) -> &'static str {
    if cfg!(windows) { windows } else { unix }
}

fn plain_shell() {
    #[cfg(unix)]
    // SAFETY: every test in this file sets the same shell before spawning.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh")
    };
}

fn open(cx: &mut TestAppContext) -> TestApp {
    plain_shell();
    let mut app = open_app_with(cx, solo_layout);
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(&mut app, "tab.repos");
    app.press("secondary-t");
    wait_until(&mut app, |cx| cx.find("terminal").is_some());
    app
}

fn rows(cx: &mut VisualTestContext) -> Vec<String> {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find(("terminal.row", i)))
            .map(|e| e.label().unwrap_or_default().to_string())
            .collect()
    })
}

fn wait_for_line(cx: &mut VisualTestContext, line: &str) {
    wait_until(cx, |cx| rows(cx).iter().any(|r| r.trim() == line));
}

fn run(cx: &mut VisualTestContext, cmd: &str) {
    cx.input(cmd);
    cx.press("enter");
}

/// Waits for shell startup to finish and blocks further prompt output before direct `feed`.
fn park_shell(cx: &mut VisualTestContext) {
    run(
        cx,
        os(
            "printf 'ready-%d\\n' 42; IFS= read -r hold",
            "Write-Host ('ready-' + 42); [void][Console]::In.ReadLine()",
        ),
    );
    wait_for_line(cx, "ready-42");
}

fn find_link(cx: &mut VisualTestContext, label: &str) -> ElementSnapshot {
    cx.update(|w, cx| {
        w.render_frame(cx);
        (0usize..)
            .map_while(|i| w.try_find(("terminal.href", i)))
            .find(|e| e.label() == Some(label))
    })
    .unwrap_or_else(|| panic!("link overlay for {label}"))
}

fn session<R>(cx: &mut VisualTestContext, f: impl FnOnce(&Session) -> R) -> R {
    cx.update(|_, cx| {
        f(Terminals::global(cx)
            .read(cx)
            .docked
            .last()
            .unwrap()
            .read(cx))
    })
}

fn feed(cx: &mut VisualTestContext, bytes: &[u8]) {
    cx.update(|window, cx| {
        let s = Terminals::global(cx)
            .read(cx)
            .docked
            .last()
            .unwrap()
            .clone();
        s.update(cx, |s, cx| {
            s.term.lock().unwrap().advance(bytes);
            cx.notify();
        });
        window.render_frame(cx);
    });
}

fn find_notice(cx: &mut VisualTestContext, after: u64, needle: &str) -> Option<u64> {
    cx.activity(|a, _| {
        a.notices
            .iter()
            .find(|n| {
                n.id > after
                    && n.title == "Link not opened"
                    && n.body.as_deref().is_some_and(|b| b.contains(needle))
            })
            .map(|n| n.id)
    })
}

fn hint_labels(app: &mut VisualTestContext) -> Vec<(String, String)> {
    app.update(|w, cx| {
        w.render_frame(cx);
        snapshots(w)
            .into_iter()
            .filter(|node| {
                node.visible()
                    && node
                        .path()
                        .last()
                        .is_some_and(|id| id.to_string().starts_with("key-hint.label."))
            })
            .filter_map(|node| {
                Some((
                    node.label()?.into(),
                    node.description().unwrap_or("").into(),
                ))
            })
            .collect()
    })
}

fn terminal_tab(w: &mut gpui_kit::Window, cx: &mut gpui_kit::App) -> (SharedString, String) {
    w.render_frame(cx);
    snapshots(w)
        .into_iter()
        .find_map(|node| {
            let id = node.path().last()?.to_string();
            id.starts_with("doc.terminal.").then(|| {
                (
                    SharedString::from(id),
                    node.label().unwrap_or("").to_owned(),
                )
            })
        })
        .expect("terminal tab")
}

fn reopen(cx: &mut VisualTestContext) -> AnyWindowHandle {
    cx.update(|w, _| w.remove_window());
    settle(cx);
    let w = cx.cx.update(detached_app::shell::open).unwrap();
    settle(cx);
    w
}

#[gpui_kit::test]
fn terminal_link_hover_plate_and_mod_click_open_url(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            "printf 'open http%s://example.invalid/docs here\\n' s",
            "Write-Host ('open http' + 's://example.invalid/docs here')",
        ),
    );
    wait_for_line(cx, "open https://example.invalid/docs here");

    let link = find_link(cx, "https://example.invalid/docs");
    let center = link.bounds().center();

    // Hovering over the URL shows the hover plate with the target.
    cx.simulate_mouse_move(center, None, Modifiers::none());
    settle(cx);
    let plate = cx.find("terminal.link-hover").expect("hover plate");
    assert_eq!(plate.label(), Some("https://example.invalid/docs"));

    // Moving off the URL clears the hover plate.
    let (b, cell) = session(cx, |s| s.layout.unwrap());
    let plain = point(b.origin.x + cell.width * 0.5, center.y);
    cx.simulate_mouse_move(plain, None, Modifiers::none());
    settle(cx);
    assert!(cx.find("terminal.link-hover").is_none());

    // Plain click does not open the link; Mod+click calls the opener.
    cx.simulate_click(center, Modifiers::none());
    settle(cx);
    assert_eq!(cx.opened_url(), None);

    let mod_key = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_click(center, mod_key);
    settle(cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/docs")
    );
}

#[gpui_kit::test]
fn refused_osc8_links_show_policy_notice_without_opening(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    park_shell(cx);
    let payload = concat!(
        "\x1b[2J\x1b[H",
        "\x1b]8;;javascript:alert(1)\x07bad-scheme\x1b]8;;\x07 ",
        "\x1b]8;;https://example.invalid/\u{202E}exe\x07bad-bidi\x1b]8;;\x07\r\n",
    );
    feed(cx, payload.as_bytes());

    let scheme_link = find_link(cx, "javascript:alert(1)");
    let scheme_center = scheme_link.bounds().center();

    cx.simulate_mouse_move(scheme_center, None, Modifiers::none());
    settle(cx);
    assert_eq!(
        cx.find("terminal.link-hover")
            .and_then(|p| p.label().map(str::to_owned))
            .as_deref(),
        Some("javascript:alert(1)")
    );

    let mod_key = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_click(scheme_center, mod_key);
    settle(cx);
    assert_eq!(cx.opened_url(), None);
    let first_id =
        find_notice(cx, 0, "scheme javascript is not supported").expect("refused scheme notice");

    let bidi_link = find_link(cx, "https://example.invalid/\u{202E}exe");
    cx.simulate_click(bidi_link.bounds().center(), mod_key);
    settle(cx);
    assert_eq!(cx.opened_url(), None);
    assert!(
        find_notice(cx, first_id, "control or invisible").is_some(),
        "refused bidi notice"
    );
}

#[gpui_kit::test]
fn navigation_hints_open_visible_terminal_links(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            "printf 'visit http%s://example.invalid/hint\\n' s",
            "Write-Host ('visit http' + 's://example.invalid/hint')",
        ),
    );
    wait_for_line(cx, "visit https://example.invalid/hint");

    // Leave terminal focus while keeping the bottom terminal visible on screen.
    cx.click("tab.repos");
    settle(cx);
    assert!(cx.find("terminal").is_some());

    cx.press("f");
    let labels = hint_labels(cx);
    let (code, _) = labels
        .iter()
        .find(|(_, name)| name == "https://example.invalid/hint")
        .expect("hint label for terminal link");
    for ch in code.chars() {
        cx.press(&ch.to_string());
    }
    settle(cx);
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.invalid/hint")
    );
}

#[gpui_kit::test]
fn terminal_tab_rename_persists_across_reopen_and_empty_resets(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let (tab_id, auto_title) = cx.update(terminal_tab);
    assert!(!auto_title.is_empty());

    // Action starts inline rename; Escape cancels without changing the title.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.rename"));
    settle(cx);
    assert!(cx.find("tab.rename").is_some());
    cx.input("discarded");
    cx.press("escape");
    settle(cx);
    assert!(cx.find("tab.rename").is_none());
    assert_eq!(cx.update(terminal_tab).1, auto_title);

    // Double-click starts inline rename; Enter commits and syncs Workspace::shown.
    cx.update(|w, cx| w.double_click(tab_id.clone(), cx));
    settle(cx);
    assert!(cx.find("tab.rename").is_some());
    cx.input("build-shell");
    cx.press("enter");
    settle(cx);
    assert!(cx.find("tab.rename").is_none());
    assert_eq!(cx.update(terminal_tab).1, "build-shell");
    assert!(matches!(
        cx.workspace(|w, _| w.shown().cloned()),
        Some(Doc::Terminal { title: Some(t), .. }) if t == "build-shell"
    ));

    // Clicking another tab blurs and commits without pulling focus back to the terminal.
    let term_focus = session(cx, |s| s.focus.clone());
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.rename"));
    settle(cx);
    cx.input("blurred-shell");
    cx.click("doc.session-overview");
    settle(cx);
    assert!(cx.find("tab.rename").is_none());
    assert_eq!(cx.update(terminal_tab).1, "blurred-shell");
    assert!(!cx.update(|w, _| term_focus.is_focused(w)));
    cx.click(tab_id.clone());
    settle(cx);

    // Empty input resets back to the automatic title.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.rename"));
    settle(cx);
    cx.press("backspace");
    cx.press("enter");
    settle(cx);
    assert_eq!(cx.update(terminal_tab).1, auto_title);

    // Rename again, then close and reopen the window to verify persistence on Doc::Terminal.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.rename"));
    settle(cx);
    cx.input("deploy-logs");
    cx.press("enter");
    settle(cx);
    assert_eq!(cx.update(terminal_tab).1, "deploy-logs");

    let again = reopen(cx);
    let restored = cx
        .update_window(again, |_, w, cx| terminal_tab(w, cx))
        .unwrap();
    assert_eq!(restored.1, "deploy-logs");
}
