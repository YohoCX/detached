use std::time::Duration;

use crate::common::*;
use detached_app::terminal::{Rgb, Session, Terminals};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    Bounds, ElementId, Modifiers, MouseButton, Pixels, Role, ScrollDelta, TestAppContext,
    VisualTestContext, point, px, size,
};

/// A plain shell, so no rc file slows the tests or changes the prompt.
fn plain_shell() {
    #[cfg(unix)]
    // SAFETY: every test of this file sets the same value before any shell starts.
    unsafe {
        std::env::set_var("SHELL", "/bin/sh")
    };
}

fn open(cx: &mut TestAppContext) -> TestApp {
    plain_shell();
    let mut app = open_app_with(cx, solo_layout);
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(&mut app, "tab.docs");
    app.press("secondary-t");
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

/// Waits for a row that is exactly `line`, as output is and an echoed command is not; a failure's
/// output shows each screen it saw.
fn wait_for_line(cx: &mut VisualTestContext, line: &str) {
    let mut seen = vec![];
    wait_until(cx, |cx| {
        let rows = rows(cx);
        if rows != seen {
            println!("{rows:#?}");
            seen = rows;
        }
        seen.iter().any(|r| r.trim() == line)
    });
}

fn run(cx: &mut VisualTestContext, cmd: &str) {
    cx.input(cmd);
    cx.press("enter");
}

const fn os(unix: &'static str, windows: &'static str) -> &'static str {
    if cfg!(windows) { windows } else { unix }
}

/// Prints 42, so the output differs from the command.
const ANSWER: &str = os("echo answer-$((6*7))", "echo \"answer-$(6*7)\"");

fn sessions(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len())
}

#[gpui_kit::test]
fn a_terminal_tab_runs_what_is_typed(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    assert!(cx.find("terminal").is_some());
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    let terminal = cx.find("terminal").unwrap();
    assert_eq!(terminal.role(), Some(Role::Terminal));
    assert!(
        terminal
            .value()
            .unwrap()
            .lines()
            .any(|line| line.trim() == "answer-42")
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_terminal_ime_commit_is_typed_without_bracketed_paste(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;

    let cx = &mut open(cx);
    run(
        cx,
        concat!(
            r"stty -echo -icanon min 1 time 0; printf '\033[?2004hime-%s\n' ready; ",
            r#"value=$(dd bs=1 count=3 2>/dev/null); stty echo icanon; "#,
            r#"test "$value" = "日" && printf 'ime-%s\n' committed"#,
        ),
    );
    wait_for_line(cx, "ime-ready");
    cx.update(|window, cx| {
        let session = Terminals::global(cx).read(cx).docked[0].clone();
        session.update(cx, |session, cx| {
            session.replace_and_mark_text_in_range(None, "に", None, window, cx);
            assert_eq!(session.marked_text_range(window, cx), Some(0..1));
            session.replace_text_in_range(None, "日", window, cx);
            assert!(session.marked_text_range(window, cx).is_none());
        });
    });
    wait_for_line(cx, "ime-committed");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_shell_without_a_locale_still_takes_non_ascii_input(cx: &mut TestAppContext) {
    // SAFETY: no other test of this file reads the locale.
    unsafe {
        for key in ["LANG", "LC_ALL", "LC_CTYPE"] {
            std::env::remove_var(key)
        }
    };
    let cx = &mut open(cx);
    run(cx, "printf 'got-%s\\n' é; locale charmap");
    wait_for_line(cx, "got-é");
    wait_for_line(cx, "UTF-8");
}

#[cfg(unix)]
#[gpui_kit::test]
fn a_local_terminal_uses_and_names_the_account_shell(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let shell = detached_core::os::login_shell();
    let name = std::path::Path::new(&shell).file_name().unwrap();
    run(cx, "printenv SHELL");
    wait_for_line(cx, &shell);
    enter_posix_shell(cx);
    run(cx, r"printf '\033]2;custom-title\007'");
    wait_until(cx, |cx| session(cx, |s| s.title() == "custom-title"));
    run(cx, r"printf '\033]2;\007'");
    wait_until(cx, |cx| {
        session(cx, |s| s.title() == name.to_string_lossy())
    });
}

#[gpui_kit::test]
fn cmd_t_opens_a_terminal_beside_the_chat_and_refocuses_it(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let repo = cx.sb.path("repos/api");
    cx.update(|_, cx| detached_app::chat::new_chat(repo.display().to_string(), cx));
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    cx.click("chat.input");
    cx.press("secondary-2");
    assert!(cx.find("rail").is_none());
    cx.input("draft");
    cx.update(|w, cx| {
        w.render_frame(cx);
        let inputs = w
            .within("chat.composer")
            .find_all_by_role(Role::MultilineTextInput);
        assert!(inputs.iter().any(|input| input.value() == Some("draft")));
    });

    cx.press("secondary-t");
    let focus = session(cx, |s| {
        assert_eq!(s.cwd, repo);
        s.focus.clone()
    });
    let focused = |cx: &mut VisualTestContext| cx.update(|w, _| focus.is_focused(w));
    assert!(focused(cx));
    assert!(
        cx.find("chat.composer").unwrap().bounds().bottom()
            <= cx.find("terminal.strip").unwrap().bounds().top()
    );

    // The same again hides the strip while the shell keeps running, and brings it back focused.
    // Ctrl+T is the shell's own, so elsewhere than on macOS the leader does it.
    let toggle = |cx: &mut VisualTestContext| {
        if cfg!(target_os = "macos") {
            return cx.press("secondary-t");
        }
        cx.leader("t");
    };
    toggle(cx);
    assert!(cx.find("terminal.strip").is_none());
    assert_eq!(sessions(cx), 1);
    toggle(cx);
    assert!(cx.find("terminal.strip").is_some());
    assert!(focused(cx));

    cx.press("secondary-2");
    assert!(cx.find("rail").is_some());
    assert!(focused(cx));
    assert_eq!(sessions(cx), 1);

    // The palette of missions lists the chat just used before the terminal.
    cx.click("chat.input");
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    let row = |cx: &mut VisualTestContext, i: usize| cx.find(("palette.row", i)).unwrap();
    let chat = row(cx, 0).label().map(String::from);
    assert_eq!(row(cx, 0).description(), Some("All repositories"));
    assert_ne!(row(cx, 1).label().map(String::from), chat);
    assert_eq!(row(cx, 1).description(), Some("All repositories"));
    cx.press("secondary-2");
    assert!(focused(cx));
    assert!(cx.find("palette").is_none());
    assert_eq!(sessions(cx), 1);
}

#[gpui_kit::test]
fn the_shell_starts_in_the_current_repo(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            "printf ok > .cwd-marker && printf 'cwd-%s\\n' match",
            "Set-Content .cwd-marker ok; Write-Host ('cwd-' + 'match')",
        ),
    );
    wait_for_line(cx, "cwd-match");
    let marker = std::fs::read_to_string(cx.sb.solo().join(".cwd-marker")).unwrap();
    assert_eq!(marker.trim(), "ok");
}

#[gpui_kit::test]
fn the_session_outlives_the_panel_switching_to_the_log(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    cx.press("secondary-9");
    assert!(cx.find("doc.log").is_some());
    assert!(cx.find("terminal.strip").is_some());
    assert!(rows(cx).iter().any(|r| r.trim() == "answer-42"));
    assert_eq!(sessions(cx), 1);
}

#[gpui_kit::test]
fn terminal_passes_b5_chords_and_keeps_shell_keys(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(size(px(1400.), px(900.)));
    if cfg!(target_os = "macos") {
        // With a second half Option+Tab leaves the terminal for it.
        let first = session(cx, |s| s.focus.clone());
        cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "pane.splitDown"));
        cx.click("terminal");
        assert!(cx.update(|w, _| first.is_focused(w)));
        cx.press("alt-tab");
        assert!(!cx.update(|w, _| first.is_focused(w)));
        cx.update(|w, cx| w.focus(&first, cx));
        settle(cx);

        cx.press("ctrl-w");
        assert_eq!(sessions(cx), 1);
        cx.press("cmd-k");
        assert!(cx.find("palette").is_some());
        cx.press("escape");
        cx.press("cmd-9");
        assert!(cx.find("doc.log").is_some());
    } else {
        // Plain Ctrl+W and Ctrl+B stay the terminal's.
        cx.press("ctrl-w");
        cx.press("ctrl-b");
        assert_eq!(sessions(cx), 1);
        assert!(cx.find("branches.picker").is_none());

        // Shift rule: Ctrl+Shift+K opens the session switcher from a terminal.
        cx.press("ctrl-shift-k");
        assert!(cx.find("palette").is_some());
        cx.press("escape");

        // Palette opened from a terminal shows the Shift form on Linux.
        cx.press("ctrl-shift-p");
        assert!(cx.find("palette.query").is_some());
        cx.input("Switch mission or tab");
        wait_until(cx, |cx| {
            cx.find(("palette.row", 0usize))
                .is_some_and(|r| r.label() == Some("Switch mission or tab"))
        });
        assert_eq!(
            cx.find(("palette.row", 0usize))
                .and_then(|r| r.description().map(str::to_owned))
                .as_deref(),
            Some("Ctrl+Shift+K")
        );
        cx.press("escape");

        // Ctrl+digit reaches the app.
        cx.press("ctrl-9");
        assert!(cx.find("doc.log").is_some());
    }
}

#[gpui_kit::test]
fn leader_works_from_a_focused_terminal(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let term_focus = session(cx, |s| s.focus.clone());
    assert!(cx.update(|w, _| term_focus.is_focused(w)));

    cx.leader("space");
    assert!(cx.find("palette.query").is_some());
    cx.press("escape");
    assert!(cx.update(|w, _| term_focus.is_focused(w)));

    cx.leader("o");
    wait_until(cx, |cx| cx.find("today").is_some());
}

#[gpui_kit::test]
fn terminal_shell_block_returns_a_chord_to_the_shell(cx: &mut TestAppContext) {
    plain_shell();
    let mut app = open_app_with(cx, |sb| {
        solo_layout(sb);
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"terminal": {"shell": ["session.switch"]}}"#,
        )
        .unwrap();
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(&mut app, "tab.docs");
    app.press("secondary-t");
    assert!(app.find("terminal").is_some());

    let switch = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-shift-k"
    };
    app.press(switch);
    assert!(app.find("palette").is_none());

    // The leader still reaches the app.
    app.leader("s");
    assert!(app.find("palette").is_some());
}

fn tap_double_shift(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.simulate_modifiers_change(Modifiers::shift());
        cx.simulate_modifiers_change(Modifiers::none());
    }
    settle(cx);
}

#[gpui_kit::test]
fn double_shift_and_custom_sequence_pass_from_terminal(cx: &mut TestAppContext) {
    plain_shell();
    let mut app = open_app_with(cx, |sb| {
        solo_layout(sb);
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"session.archive": "Cmd+Shift+Y R"}"#,
        )
        .unwrap();
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(&mut app, "tab.docs");
    app.press("secondary-t");
    let term_focus = session(&mut app, |s| s.focus.clone());
    assert!(app.update(|w, _| term_focus.is_focused(w)));

    tap_double_shift(&mut app);
    assert!(app.find("palette.query").is_some());
    app.press("escape");
    assert!(app.update(|w, _| term_focus.is_focused(w)));

    // Custom sequence whose first stroke passes the terminal rule opens History from a terminal.
    app.press("secondary-shift-y");
    app.press("r");
    wait_until(&mut app, |cx| cx.find("history.page").is_some());
}

#[gpui_kit::test]
fn double_shift_stops_in_terminal_when_blocked_by_terminal_shell(cx: &mut TestAppContext) {
    plain_shell();
    let mut app = open_app_with(cx, |sb| {
        solo_layout(sb);
        std::fs::write(
            sb.state.config_dir.join("keymap.json"),
            r#"{"terminal": {"shell": ["search.everywhere"]}}"#,
        )
        .unwrap();
    });
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(&mut app, "tab.docs");
    app.press("secondary-t");
    tap_double_shift(&mut app);
    assert!(app.find("palette.query").is_none());
}

#[gpui_kit::test]
fn closing_a_terminal_pane_hands_input_to_the_adjacent_shell(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let first = session(cx, |s| s.focus.clone());
    cx.click("terminal.split.toggle");
    wait_until(cx, |cx| sessions(cx) == 2);
    let second = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[1].clone());
    wait_until(cx, |cx| {
        cx.update(|w, cx| second.read(cx).focus.is_focused(w))
    });
    cx.update(|w, cx| {
        Terminals::global(cx).update(cx, |t, cx| t.close(&second, w, cx));
        assert!(first.is_focused(w), "input belongs to the surviving shell");
    });
}

#[gpui_kit::test]
fn exiting_the_shell_closes_its_tab_and_the_last_one_the_panel(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let first = session(cx, |s| s.focus.clone());
    cx.update(|w, cx| detached_app::dock::open("terminal", w, cx));
    wait_until(cx, |cx| sessions(cx) == 2);
    let second = session(cx, |s| s.focus.clone());
    wait_until(cx, |cx| cx.update(|w, _| second.is_focused(w)));
    run(cx, "exit");
    wait_until(cx, |cx| sessions(cx) == 1);
    assert!(cx.update(|w, _| first.is_focused(w)));
    run(cx, "exit");
    wait_until(cx, |cx| sessions(cx) == 0);
    assert!(cx.find("terminal").is_none());
}

#[cfg(unix)]
#[gpui_kit::test]
fn closing_a_shell_that_ignores_the_hangup_still_ends_its_session(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    enter_posix_shell(cx);
    let term = session(cx, |s| std::sync::Arc::downgrade(&s.term));
    // It keeps its side of the PTY open until the master's last copy is closed.
    run(cx, "trap '' HUP");
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    wait_until(cx, |cx| session(cx, |s| s.pty_id().is_some()));
    let (id, cwd) = session(cx, |s| (s.pty_id().unwrap(), s.cwd.clone()));
    cx.update(|_, cx| {
        assert_eq!(kernel::pty::Ptys::get(cx).cwd(id.as_u64()), Some(cwd));
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    wait_until(cx, |cx| sessions(cx) == 0);
    wait_until(cx, |_| term.strong_count() == 0);
    assert!(cx.update(|_, cx| kernel::pty::Ptys::get(cx).cwd(id.as_u64()).is_none()));
}

#[gpui_kit::test]
fn closing_an_idle_terminal_tab_ends_its_session_without_prompting(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let held = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    let term = cx.update(|_, cx| std::sync::Arc::downgrade(&held.read(cx).term));
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    wait_until(cx, |cx| {
        session(cx, |s| s.pty_id().is_some() && !s.running())
    });
    let (id, cwd) = session(cx, |s| (s.pty_id().unwrap(), s.cwd.clone()));
    cx.update(|_, cx| {
        assert_eq!(kernel::pty::Ptys::get(cx).cwd(id.as_u64()), Some(cwd));
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    assert!(cx.find("closing").is_none());
    wait_until(cx, |cx| sessions(cx) == 0);
    cx.update(|_, cx| {
        assert!(held.read(cx).pty_id().is_none());
        assert!(kernel::pty::Ptys::get(cx).cwd(id.as_u64()).is_none());
        drop(held);
    });
    wait_until(cx, |_| term.strong_count() == 0);
}

#[gpui_kit::test]
fn a_right_click_in_a_shell_offers_copy_paste_and_find(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    let menu = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| w.right_click("terminal", cx));
        settle(cx);
    };
    menu(cx);
    let copy = cx.find("terminal.menu.copy").unwrap();
    assert_eq!(copy.disabled(), Some(true), "nothing is selected");
    cx.click("terminal.menu.all");
    menu(cx);
    cx.click("terminal.menu.copy");
    let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    assert!(copied.contains("answer-42"), "{copied}");
    menu(cx);
    cx.click("terminal.menu.find");
    settle(cx);
    assert!(cx.find("terminal.find").is_some());
}

#[cfg(windows)]
#[gpui_kit::test]
fn closing_a_tab_ends_its_conpty_session_and_its_child(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let held = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    let term = cx.update(|_, cx| std::sync::Arc::downgrade(&held.read(cx).term));
    let pid_file = cx.sb.path("child.pid");
    run(
        cx,
        &format!(
            "$p = Start-Process -NoNewWindow -PassThru -FilePath powershell \
             -ArgumentList '-NoProfile','-Command','Start-Sleep 60'; \
             $p.Id | Set-Content -LiteralPath '{}'; Write-Output ('child-' + 'ready')",
            pid_file.display()
        ),
    );
    wait_for_line(cx, "child-ready");
    wait_until(cx, |cx| session(cx, |s| s.pty_id().is_some()));
    let (id, cwd) = session(cx, |s| (s.pty_id().unwrap(), s.cwd.clone()));
    let child_pid: u32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(detached_core::testutil::alive(child_pid));
    assert!(session(cx, Session::running));
    cx.update(|_, cx| {
        assert_eq!(kernel::pty::Ptys::get(cx).cwd(id.as_u64()), Some(cwd));
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    assert!(cx.find("closing").is_some());
    cx.click("closing.cancel");
    settle(cx);
    assert_eq!(sessions(cx), 1);
    assert!(detached_core::testutil::alive(child_pid));
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    assert!(cx.find("closing").is_some());
    cx.click("closing.go");
    wait_until(cx, |cx| sessions(cx) == 0);
    wait_until(cx, |_| !detached_core::testutil::alive(child_pid));
    cx.update(|_, cx| {
        assert!(held.read(cx).pty_id().is_none());
        assert!(kernel::pty::Ptys::get(cx).cwd(id.as_u64()).is_none());
        drop(held);
    });
    wait_until(cx, |_| term.strong_count() == 0);
}

struct Cell {
    row: usize,
    col: usize,
    text: String,
    wide: bool,
    fg: Option<Rgb>,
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

/// The cells of the row that reads `line`.
fn line(cx: &mut VisualTestContext, line: &str) -> Vec<Cell> {
    let row = rows(cx).iter().position(|r| r.trim() == line).unwrap();
    let mut cells = Vec::new();
    session(cx, |s| {
        s.term.lock().unwrap().screen(|c| {
            if c.row == row {
                cells.push(Cell {
                    row: c.row,
                    col: c.col,
                    text: c.text.to_string(),
                    wide: c.wide,
                    fg: c.fg,
                })
            }
        })
    });
    assert!(cells.iter().all(|c| c.row == row));
    cells
}

/// Prints the shell's rows and columns and waits for them to be the session's grid.
fn shell_sees_the_grid(cx: &mut VisualTestContext) {
    run(
        cx,
        os(
            "stty size",
            "$s = $Host.UI.RawUI.WindowSize; \"$($s.Height) $($s.Width)\"",
        ),
    );
    wait_until(cx, |cx| {
        let grid = session(cx, |s| s.grid);
        let size = format!("{} {}", grid.rows, grid.cols);
        rows(cx).iter().any(|r| r.trim() == size)
    });
}

#[gpui_kit::test]
fn colors_come_from_the_theme_and_the_app(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            r"printf '\033[31mR\033[38;2;1;2;3mT\033[0m\n'",
            "$e = [char]27; Write-Host \"$e[31mR$e[38;2;1;2;3mT$e[0m\"",
        ),
    );
    wait_for_line(cx, "RT");
    let cells = line(cx, "RT");
    let red = cx.update(|_, cx| kit::theme(cx).ansi[1].to_rgb());
    let r = cells[0].fg.unwrap();
    let near = |a: u8, b: f32| (f32::from(a) - b * 255.).abs() <= 1.;
    assert!(near(r.r, red.r) && near(r.g, red.g) && near(r.b, red.b));
    assert_eq!(cells[1].fg, Some(Rgb { r: 1, g: 2, b: 3 }));
}

/// The terminal's caret: where it was painted and how lit.
fn caret(cx: &mut VisualTestContext) -> Option<(Bounds<Pixels>, f32)> {
    cx.update(|w, cx| {
        w.simulate_next_frame(cx);
        w.render_frame(cx);
        let (scale, fg) = (w.scale_factor(), kit::colors(cx).t1);
        let width = kit::tokens::CARET.scale(scale);
        w.painted_quads().into_iter().find_map(|q| {
            let color = q.background.as_solid()?;
            let ours = color.alpha(1.) == fg.alpha(1.)
                && q.bounds.size.width == width
                && q.corner_radii.top_left.as_f32() > 0.;
            ours.then(|| (q.bounds.map(|v| px(v.as_f32() / scale)), color.a))
        })
    })
}

/// Where the terminal's caret belongs: the left edge of its cell.
fn cursor_cell(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    session(cx, |s| {
        let mut at = None;
        s.term.lock().unwrap().screen(|c| at = at.or(c.cursor));
        let (screen, cell) = s.layout.unwrap();
        Bounds::new(screen.origin + at.unwrap().at(cell), cell)
    })
}

/// The program's bytes, past the shell, and whether the caret stands where they put the cursor.
fn stands_after(cx: &mut VisualTestContext, bytes: &str) -> bool {
    session(cx, |s| s.term.lock().unwrap().advance(bytes.as_bytes()));
    let off = caret(cx).unwrap().0.origin - cursor_cell(cx).origin;
    off.x.abs() <= px(1.) && off.y.abs() <= px(1.)
}

#[gpui_kit::test]
fn the_bar_glides_after_a_key_and_jumps_when_a_program_moves_it(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    // A program that takes keys in silence, as an echo would move the cursor too.
    run(
        cx,
        os(
            "stty -echo; echo answer-$((6*7)); cat > /dev/null",
            "echo \"answer-$(6*7)\"; while ($true) { $null = [Console]::ReadKey($true) }",
        ),
    );
    wait_for_line(cx, "answer-42");
    wait_until(cx, |cx| caret(cx).is_some());
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(stands_after(cx, "\x1b[2J\x1b[3;1Hab"));
    assert!(stands_after(cx, "\x1b[3;20H"), "no key was pressed");
    cx.update(|_, cx| {
        let s = Terminals::global(cx)
            .read(cx)
            .docked
            .last()
            .unwrap()
            .clone();
        s.update(cx, |s, cx| s.input(b"x".to_vec(), cx));
    });
    assert!(!stands_after(cx, "\x1b[3;40H"), "it glides to its place");
    cx.executor().advance_clock(kit::caret::GLIDE);
    assert!(stands_after(cx, ""));
    assert!(stands_after(cx, "\x1b[5;1H"), "another line");
    assert!(stands_after(cx, "\x1b[?1049h\x1b[5;1H"));
    assert!(stands_after(cx, "\x1b[5;30H"), "the alternate screen");
}

#[gpui_kit::test]
fn a_block_or_a_hidden_cursor_leaves_no_bar(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    wait_until(cx, |cx| caret(cx).is_some());
    let mut lit = |bytes: &[u8]| {
        session(cx, |s| s.term.lock().unwrap().advance(bytes));
        caret(cx).map(|c| c.1)
    };
    assert_eq!(lit(b"\x1b[2 q"), None);
    assert_eq!(lit(b"\x1b[6 q"), Some(1.));
    assert_eq!(lit(b"\x1b[?25l"), None);
}

#[gpui_kit::test]
fn a_wide_character_takes_two_columns(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            r"printf '\344\270\255x\n'",
            "Write-Host \"$([char]0x4e2d)x\"",
        ),
    );
    wait_for_line(cx, "中x");
    let cells = line(cx, "中x");
    let first = (cells[0].text.as_str(), cells[0].col, cells[0].wide);
    assert_eq!(first, ("中", 0, true));
    assert_eq!((cells[1].text.as_str(), cells[1].col), ("x", 2));
}

#[gpui_kit::test]
fn the_shell_sees_the_new_size(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(900.)));
    shell_sees_the_grid(cx);
    let before = session(cx, |s| s.grid.rows);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1400.), gpui_kit::px(640.)));
    wait_until(cx, |cx| {
        cx.update(|w, cx| w.render_frame(cx));
        session(cx, |s| s.grid.rows) < before
    });
    shell_sees_the_grid(cx);
}

#[gpui_kit::test]
fn scrolling_back_shows_history_and_typing_returns(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, os("seq 1 300", "1..300"));
    wait_for_line(cx, "300");
    assert!(!rows(cx).iter().any(|r| r.trim() == "1"));
    cx.update(|w, cx| w.scroll("terminal", ScrollDelta::Lines(point(0., 1000.)), cx));
    wait_for_line(cx, "1");
    assert!(!rows(cx).iter().any(|r| r.trim() == "300"));
    cx.input("x");
    wait_for_line(cx, "300");
    assert!(!rows(cx).iter().any(|r| r.trim() == "1"));
}

#[gpui_kit::test]
fn a_drag_selects_what_copy_takes(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, "echo hello-world");
    wait_for_line(cx, "hello-world");
    let row = rows(cx)
        .iter()
        .position(|r| r.trim() == "hello-world")
        .unwrap();
    let (b, cell) = session(cx, |s| s.layout.unwrap());
    let at = |col: f32| {
        let y = b.origin.y + cell.height * (row as f32 + 0.5);
        point(b.origin.x + cell.width * col, y)
    };
    let none = Modifiers::none();
    let copy = |cx: &mut VisualTestContext| {
        settle(cx);
        cx.update(|_, cx| {
            let s = Terminals::global(cx)
                .read(cx)
                .docked
                .last()
                .unwrap()
                .clone();
            s.update(cx, |s, cx| assert!(s.copy(cx)));
        });
        cx.read_from_clipboard().and_then(|c| c.text())
    };
    cx.simulate_mouse_down(at(0.2), MouseButton::Left, none);
    cx.simulate_mouse_move(at(4.8), MouseButton::Left, none);
    cx.simulate_mouse_up(at(4.8), MouseButton::Left, none);
    assert_eq!(copy(cx).as_deref(), Some("hello"));
    cx.simulate_click(at(8.5), none);
    cx.simulate_click(at(8.5), none);
    assert_eq!(copy(cx).as_deref(), Some("hello-world"));
}

#[gpui_kit::test]
fn the_tab_shows_the_memory_of_the_shell(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.click("terminal.new");
    wait_until(cx, |cx| sessions(cx) == 2);
    let id = cx.update(|_, cx| {
        Terminals::global(cx).read(cx).docked[1]
            .entity_id()
            .as_u64()
    });
    let tab_id = gpui_kit::SharedString::from(format!("doc.terminal.{id}"));
    wait_until(cx, |cx| {
        cx.find(tab_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|tip| tip.ends_with(" MB"))
    });
    let label = cx
        .find(tab_id)
        .and_then(|e| e.label().map(String::from))
        .unwrap_or_default();
    assert!(
        !label.ends_with(" MB"),
        "live RSS must stay in tab tooltip, not title: {label}"
    );
}

#[gpui_kit::test]
fn a_missing_worktree_opens_the_terminal_in_the_workspace_folder(cx: &mut TestAppContext) {
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let folder = cx.sb.state.get_settings().workspaces[0].folders[0].clone();
    std::fs::remove_dir_all(cx.sb.path("repos/api")).unwrap();
    cx.press("secondary-t");
    session(cx, |s| assert_eq!(s.cwd, std::path::Path::new(&folder)));
}

#[cfg(unix)]
#[gpui_kit::test]
fn host_and_local_tabs_switch_and_the_host_screen_resumes_without_replay(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use detached_app::remote::{self, PathInfo};
    use detached_core::error::Error;
    use detached_remote::PathKind;
    use futures::channel::mpsc;
    use futures::future::{AbortHandle, Abortable};
    use futures::{SinkExt, StreamExt};
    use gpui_kit::{ClipboardItem, Entity, SharedString};
    use kernel::calls::{self, Pipe, WriteOutcome};
    use kernel::pty::{Control, Event, Size};
    use kernel::remote::{LinkState, Remote};
    use kernel::workspace::Workspace;

    let host = cx.new_app();
    let mut client = open_app(cx);
    let sb = Sandbox::new();
    let cwd = sb.dir.path().to_path_buf();
    detached_core::api::add_folder(&sb.state, None, cwd.display().to_string()).unwrap();
    let (server, mut incoming) = mpsc::channel::<(Pipe, _)>(4);
    let _listener = host.update(|cx| {
        kernel::init(Arc::new(sb.state), cx);
        detached_app::register(cx);
        kernel::spawn(cx, async move |cx| {
            while let Some((pipe, abort)) = incoming.next().await {
                let serve = cx.update(|cx| calls::serve_local(cx, pipe));
                cx.spawn(async move |_| {
                    let _ = Abortable::new(serve, abort).await;
                })
                .detach();
            }
        })
    });
    wait_until(&mut client, |_| {
        host.read(|cx| kernel::settings::Settings::ready(cx) && !kernel::invalidate::rescanning(cx))
    });
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());

    let online = Rc::new(Cell::new(true));
    let pipes = Rc::new(RefCell::new(Vec::<AbortHandle>::new()));
    let (remote, witness) = host.read(|host| {
        client.update(|_, cx| {
            let (online, pipes) = (online.clone(), pipes.clone());
            let remote = Remote::connect(
                "home".into(),
                workspace.clone(),
                move || {
                    let (online, pipes, mut server) =
                        (online.clone(), pipes.clone(), server.clone());
                    async move {
                        if !online.get() {
                            return Err(Error::Other("fixture disconnected".into()));
                        }
                        let (client, host) = Pipe::pair();
                        let (handle, abort) = AbortHandle::new_pair();
                        pipes.borrow_mut().push(handle);
                        server
                            .send((host, abort))
                            .await
                            .map_err(|err| Error::Other(err.to_string()))?;
                        Ok(client)
                    }
                },
                cx,
            );
            let witness = Remote::loopback("witness".into(), workspace, host, cx);
            (remote, witness)
        })
    });
    wait_until(&mut client, |cx| {
        cx.update(|_, cx| {
            remote.read(cx).state() == &LinkState::Online
                && witness.read(cx).state() == &LinkState::Online
        })
    });
    let executor = client.foreground_executor().clone();
    let other = client.update(|_, cx| {
        remote::register_host("Home".into(), remote.clone(), cx);
        remote::set_host_path(
            "home",
            Some(PathInfo {
                kind: PathKind::Relayed,
                latency_ms: Some(48),
            }),
            cx,
        );
        remote::switch_to_host(remote.clone(), cx);
        witness.read(cx).scope().clone()
    });
    client.press("secondary-t");
    wait_until(&mut client, |cx| {
        sessions(cx) == 1 && cx.find("terminal.link").is_some()
    });
    let reattached = client.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    let pty = client.update(|_, cx| {
        let session = reattached.read(cx);
        assert_eq!(session.cwd, cwd);
        session.host_target().unwrap().1.clone()
    });
    let host_tab = SharedString::from(format!("doc.terminal.{}", reattached.entity_id().as_u64()));
    let link_label = "On Home · Online · via relay 48 ms";
    assert_eq!(
        client.find("terminal.link").unwrap().label(),
        Some(link_label)
    );
    assert!(
        client.find("terminal.scope").is_none(),
        "machine matching the mission is not named"
    );
    assert!(client.update(
        |_, cx| !reattached.read(cx).polling_memory() && reattached.read(cx).memory.is_none()
    ));

    client.click("terminal.new");
    wait_until(&mut client, |cx| cx.find("terminal.local").is_some());
    client.click("terminal.local");
    wait_until(&mut client, |cx| {
        sessions(cx) == 2 && cx.find("terminal.link").is_none()
    });
    assert!(
        !client
            .find(host_tab.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|tip| tip.ends_with(" MB"))
    );
    let local_cwd = client.sb.path("repos");
    session(&mut client, |s| {
        assert!(s.host_target().is_none());
        assert_eq!(s.cwd, local_cwd);
    });
    let local_tab = client.update(|_, cx| {
        let id = Terminals::global(cx).read(cx).docked[1]
            .entity_id()
            .as_u64();
        SharedString::from(format!("doc.terminal.{id}"))
    });
    client.update(|w, cx| {
        w.render_frame(cx);
        let badge = w.within(local_tab.clone()).find("terminal.scope");
        assert_eq!(badge.label(), Some(HERE));
    });
    client.click(host_tab.clone());
    assert!(client.update(|w, cx| reattached.read(cx).focus.is_focused(w)));
    client.press("secondary-shift-t");
    wait_until(&mut client, |cx| {
        sessions(cx) == 3 && cx.find("terminal.link").is_none()
    });
    client.click(host_tab.clone());
    assert_eq!(sessions(&mut client), 3);

    let attach = client.update(|_, cx| other.attach_pty(cx, &pty, 0));
    let mut driver = executor.block_test(attach).unwrap();
    while !matches!(
        executor.block_test(driver.recv()).unwrap(),
        Event::Ready { .. }
    ) {}
    let live = client.update(|_, cx| {
        Session::attach_hosted(cwd.clone(), other.clone(), pty.clone(), cx).unwrap()
    });
    let cx = &mut *client;
    let snapshot = |cx: &mut VisualTestContext, view: &Entity<Session>| {
        cx.update(|_, cx| {
            let session = view.read(cx);
            let mut cells = Vec::new();
            session
                .term
                .lock()
                .unwrap()
                .screen(|c| cells.push((c.row, c.col, c.text.to_owned(), c.cursor.is_some())));
            (
                (session.grid.cols, session.grid.rows),
                session.mode(),
                cells,
            )
        })
    };
    let scrollback = |cx: &mut VisualTestContext, view: &Entity<Session>| {
        cx.update(|_, cx| view.read(cx).term.lock().unwrap().scroll(1000));
        let history = snapshot(cx, view);
        cx.update(|_, cx| view.read(cx).term.lock().unwrap().scroll_to_bottom());
        history
    };
    let send = |driver: &mut calls::PtyLink, line: &str| {
        executor
            .block_test(driver.send(Control::Input(format!("{line}\n").into_bytes())))
            .unwrap();
    };
    wait_until(cx, |cx| {
        cx.update(|window, cx| {
            window.render_frame(cx);
            let s = reattached.read(cx);
            s.host_status().is_none()
                && s.layout.is_some_and(|(bounds, cell)| {
                    s.grid.cols == (bounds.size.width / cell.width) as usize
                        && s.grid.rows == (bounds.size.height / cell.height) as usize
                })
        })
    });
    executor
        .block_test(driver.send(Control::TakeControl))
        .unwrap();
    send(
        &mut driver,
        concat!(
            r"stty -echo -icanon min 1 time 0; printf '\033[?996n'; ",
            r#"scheme=$(dd bs=1 count=9 2>/dev/null); stty echo icanon; "#,
            r#"case "$scheme" in "$(printf '\033[?997;1n')"|"$(printf '\033[?997;2n')") printf 'scheme-%s\n' replied;; esac"#,
        ),
    );
    wait_for_line(cx, "scheme-replied");
    send(&mut driver, "printenv SHELL");
    wait_for_line(cx, &detached_core::os::login_shell());
    send(&mut driver, POSIX_SHELL);
    wait_for_line(cx, "detached-test-shell>");
    send(
        &mut driver,
        concat!(
            r"stty -echo; PS1=''; printf '\033[3J\033[2J\033[H\033[?1h\033[?2004h\033[?1002h\033[?1006h'; ",
            r"i=1; while [ $i -le 80 ]; do printf 'history-%03d\n' $i; i=$((i+1)); done; ",
            r"printf '\033]2;history-ready\007'",
        ),
    );
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            [&live, &reattached]
                .iter()
                .all(|s| s.read(cx).title() == "history-ready")
        })
    });
    let history = scrollback(cx, &live);
    let text: String = history.2.iter().map(|(_, _, c, _)| c.as_str()).collect();
    assert!(text.contains("history-001"));
    assert_eq!(history, scrollback(cx, &reattached));
    send(
        &mut driver,
        r"printf '\033[3;6H\033[?1049h\033[2;4Hbefore\033[2;10H\033]2;before-drop\007'",
    );
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            [&live, &reattached]
                .iter()
                .all(|s| s.read(cx).title() == "before-drop" && s.read(cx).host_status().is_none())
        })
    });
    let before = snapshot(cx, &live);
    assert_eq!(before, snapshot(cx, &reattached));
    assert!(before.1.alt_screen && before.1.app_cursor && before.1.bracketed_paste);
    assert!(before.1.sgr_mouse && before.1.mouse_drag);
    assert!(
        before
            .2
            .iter()
            .any(|(row, col, _, cursor)| *row == 1 && *col == 9 && *cursor)
    );

    online.set(false);
    for pipe in pipes.borrow_mut().drain(..) {
        pipe.abort();
    }
    wait_until(cx, |cx| {
        cx.find("terminal.host-status")
            .and_then(|e| e.label().map(str::to_owned))
            .is_some_and(|s| s.contains("Terminal input is paused."))
    });
    run(cx, "echo unexpected > paused-input");
    cx.click(local_tab);
    assert!(cx.find("terminal.host-status").is_none());
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    cx.click(host_tab.clone());

    executor
        .block_test(driver.send(Control::Resize(Size {
            cols: 42,
            rows: 12,
            pixel_width: 336,
            pixel_height: 192,
        })))
        .unwrap();
    send(
        &mut driver,
        concat!(
            r"stty -icanon min 1 time 0; printf '\033[5;9H\033[6n'; ",
            r#"reply=$(dd bs=1 count=6 2>/dev/null); stty icanon; "#,
            r#"if [ "$reply" = "$(printf '\033[5;9R')" ]; then "#,
            r"printf '\033]52;c;aGlzdG9yaWNhbA==\007\033[6;8Hafter\033[6;14H\033]2;reply-ok\007'; fi",
        ),
    );
    wait_until(cx, |cx| {
        cx.update(|_, cx| live.read(cx).title() == "reply-ok")
    });
    wait_until(cx, |cx| {
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some("historical")
    });
    cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));

    online.set(true);
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            reattached.read(cx).host_status().is_none() && reattached.read(cx).title() == "reply-ok"
        })
    });
    let fresh = cx.update(|_, cx| {
        Session::attach_hosted(cwd.clone(), other.clone(), pty.clone(), cx).unwrap()
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| fresh.read(cx).host_status().is_none())
    });
    let after = snapshot(cx, &live);
    assert_eq!(after.0, (42, 12));
    assert!(after.1.alt_screen);
    assert!(
        after
            .2
            .iter()
            .any(|(row, col, _, cursor)| *row == 5 && *col == 13 && *cursor)
    );
    assert_eq!(after, snapshot(cx, &reattached));
    assert_eq!(after, snapshot(cx, &fresh));
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("keep")
    );
    assert!(cx.find("terminal.host-status").is_none());

    let link_b = cx.find("terminal.link").unwrap().bounds();
    let take_b = cx.find("terminal.take-control").unwrap().bounds();
    let row0_before = cx.find(("terminal.row", 0usize)).unwrap().bounds();
    assert!(
        (link_b.center().y - take_b.center().y).abs() <= px(2.),
        "take-control must share terminal.link row: {link_b:?} vs {take_b:?}"
    );
    cx.click("terminal.take-control");
    wait_until(cx, |cx| cx.find("terminal.take-control").is_none());
    let row0_after = cx.find(("terminal.row", 0usize)).unwrap().bounds();
    assert!(
        (row0_before.origin.y - row0_after.origin.y).abs() <= px(0.5),
        "taking control must not shift PTY height: {row0_before:?} vs {row0_after:?}"
    );
    cx.update(|_, cx| {
        reattached.update(cx, |s, cx| {
            // Block before the shell can emit the next prompt's modes.
            s.write(
                concat!(
                    r"printf '\033[?1049l\033[?2004l\033]2;primary-again\007'; ",
                    "IFS= read -r hold\n",
                )
                .as_bytes()
                .to_vec(),
                cx,
            );
        });
    });
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            [&live, &reattached, &fresh]
                .iter()
                .all(|s| s.read(cx).title() == "primary-again")
        })
    });
    let primary = snapshot(cx, &live);
    assert!(!primary.1.alt_screen);
    assert!(!primary.1.bracketed_paste);
    assert_eq!(primary, snapshot(cx, &reattached));
    assert_eq!(primary, snapshot(cx, &fresh));
    let history = scrollback(cx, &live);
    let text: String = history.2.iter().map(|(_, _, c, _)| c.as_str()).collect();
    assert!(text.contains("history-001"));
    assert!(!cwd.join("paused-input").exists());
    assert_eq!(history, scrollback(cx, &reattached));
    assert_eq!(history, scrollback(cx, &fresh));

    let close = cx.update(|_, cx| other.close_pty(cx, &pty));
    assert!(matches!(
        executor.block_test(close),
        WriteOutcome::Confirmed(())
    ));
    wait_until(cx, |cx| {
        sessions(cx) == 2 && cx.find(host_tab.clone()).is_none()
    });
}

fn last_cwd(cx: &mut VisualTestContext) -> std::path::PathBuf {
    cx.update(|_, cx| {
        let shells = Terminals::global(cx);
        let last = shells.read(cx).docked.last().unwrap();
        last.read(cx).cwd.clone()
    })
}

#[gpui_kit::test]
fn a_terminal_of_a_mission_opens_in_the_folder_of_its_checkouts(cx: &mut TestAppContext) {
    let mut id = String::new();
    let app = &mut open_app_with(cx, |sb| {
        let trees = ["api", "web"].map(|name| {
            let main = repo(sb, name);
            let tree = sb.path("trees").join(name).display().to_string();
            sb.git(&main, &["worktree", "add", "-qb", "topic", &tree]);
            tree
        });
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        id = detached_core::sessions::adopt(&sb.state, &ws, "Topic", &trees)
            .unwrap()
            .id;
    });
    enter_room(app, &id);
    app.press("secondary-t");
    wait_until(app, |cx| sessions(cx) == 1);
    assert_eq!(last_cwd(app), app.sb.path("trees"));
}

#[cfg(unix)]
#[gpui_kit::test]
fn terminals_open_at_once_in_the_folder_of_all_and_the_plus_names_each_repository(
    cx: &mut TestAppContext,
) {
    use std::sync::Arc;

    use detached_core::api;
    use kernel::remote::{LinkState, Remote};

    plain_shell();
    let app = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        repo(sb, "web");
    });
    let api = app.sb.path("repos/api").display().to_string();
    let web = app.sb.path("repos/web").display().to_string();
    app.workspace(|w, cx| w.set_current(Some(api.clone()), cx));
    settle(app);

    let folder = app.sb.path("repos");
    for keys in ["secondary-t", "secondary-shift-t"] {
        app.press(keys);
        wait_until(app, |cx| sessions(cx) == 1);
        assert!(app.find("palette").is_none());
        session(app, |s| assert_eq!(s.cwd, folder));
        close_terminal(app);
        wait_until(app, |cx| sessions(cx) == 0);
    }

    app.press("secondary-t");
    wait_until(app, |cx| cx.find("terminal.new").is_some());
    app.click("terminal.new");
    assert!(app.find("terminal.folder").is_some());
    assert!(
        app.find(("terminal.repo", 2usize)).is_none(),
        "the worktree of a mission"
    );
    assert!(app.find("terminal.local").is_none(), "there is one machine");
    let at = (0usize..2).find(|&i| {
        let row = app.find(("terminal.repo", i));
        row.is_some_and(|e| e.label() == Some("web"))
    });
    app.click(("terminal.repo", at.unwrap()));
    wait_until(app, |cx| sessions(cx) == 2);
    assert_eq!(last_cwd(app), std::path::Path::new(&web));
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(api)
    );

    let host = cx.new_app();
    let sb = Sandbox::new();
    let h_api = repo(&sb, "api");
    let h_web = repo(&sb, "web");
    let (ws, _) = api::add_folder_in(
        &sb.state,
        None,
        h_api.parent().unwrap().display().to_string(),
    )
    .unwrap();
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| {
        kernel::init(Arc::new(state), cx);
        detached_app::register(cx);
    });
    let remote =
        host.read(|host| app.update(|_, cx| Remote::loopback("Home".into(), ws, host, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    let h_api_str = h_api.display().to_string();
    app.workspace(|w, cx| {
        w.switch_scope(&scope, cx);
        w.set_current(Some(h_api_str.clone()), cx);
    });
    wait_until(app, |cx| {
        cx.workspace(|w, cx| w.view(cx).session_repos().len() == 2)
    });

    // Open a local terminal first to reveal the remote strip's '+' menu.
    app.press("secondary-shift-t");
    wait_until(app, |cx| cx.find("terminal.new").is_some());
    let there = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            gpui_kit::base::test_support::texts(w)
                .iter()
                .any(|t| t.text() == "On Home")
        })
    };
    let open = |cx: &mut TestApp, id: ElementId| {
        let before = sessions(cx);
        cx.click("terminal.new");
        wait_until(cx, there);
        assert!(cx.find("terminal.local").is_some());
        cx.click(id);
        wait_until(cx, |cx| sessions(cx) == before + 1);
        last_cwd(cx)
    };
    let all = open(app, "terminal.folder".into());
    assert_eq!(all, h_web.parent().unwrap());
    app.click("terminal.new");
    let at = (0usize..2).find(|&i| {
        let row = app.find(("terminal.repo", i));
        row.is_some_and(|e| e.label() == Some("web"))
    });
    app.press("escape");
    assert_eq!(open(app, ("terminal.repo", at.unwrap()).into()), h_web);
    assert_eq!(
        app.workspace(|w, cx| w.view(cx).current().map(String::from)),
        Some(h_api_str)
    );
}

#[cfg(unix)]
#[gpui_kit::test]
fn the_plus_opens_a_terminal_on_a_machine_without_repositories(cx: &mut TestAppContext) {
    use kernel::remote::{LinkState, Remote};

    plain_shell();
    let mut server = cx.new_app();
    let mut bare = String::new();
    let home = open_app_with(&mut server, |sb| {
        bare = detached_core::api::save_workspace(&sb.state, "Bare".into(), None).unwrap();
    });
    let app = &mut open_app(cx);
    let remote =
        home.read(|server| app.update(|_, cx| Remote::loopback("Home".into(), bare, server, cx)));
    wait_until(app, |cx| {
        cx.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let scope = app.update(|_, cx| remote.read(cx).scope().id().clone());
    app.workspace(|w, cx| w.switch_scope(&scope, cx));
    app.press("secondary-shift-t");
    wait_until(app, |cx| cx.find("terminal.new").is_some());
    app.click("terminal.new");
    app.click("terminal.bare");
    wait_until(app, |cx| sessions(cx) == 2);
    let there = app.update(|_, cx| {
        let last = Terminals::global(cx).read(cx).docked[1].read(cx);
        last.host_target().map(|(scope, _)| scope.id().clone())
    });
    assert_eq!(there, Some(scope));
}

#[gpui_kit::test]
fn hiding_terminal_pauses_memory_poll(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let term = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let s = term.read(cx);
            s.memory.is_some() && s.polling_memory()
        })
    });

    cx.leader("o");
    wait_until(cx, |cx| cx.find("today").is_some());
    wait_until(cx, |cx| cx.update(|_, cx| !term.read(cx).polling_memory()));

    cx.press("secondary-t");
    wait_until(cx, |cx| {
        cx.find("terminal").is_some() && cx.update(|_, cx| term.read(cx).polling_memory())
    });
}

#[gpui_kit::test]
fn a_local_hosted_terminal_shows_memory_and_pauses_when_hidden(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, solo_layout);
    let solo = cx.sb.solo().display().to_string();
    cx.workspace(|w, cx| w.set_current(Some(solo), cx));
    open_tab(cx, "tab.docs");

    #[cfg(unix)]
    let _runtime = {
        let runtime = tempfile::Builder::new()
            .prefix("dt-mem-")
            .tempdir_in("/tmp")
            .unwrap();
        let config = cx.sb.state.config_dir.clone();
        cx.update(|_, cx| {
            let ptys = kernel::pty::Ptys::get(cx);
            ptys.configure_broker(
                runtime.path().into(),
                config,
                env!("CARGO_BIN_EXE_detached").into(),
                false,
            )
            .unwrap();
            assert!(ptys.broker_available());
        });
        cx.press("secondary-t");
        wait_until(cx, |cx| sessions(cx) == 1);
        runtime
    };

    #[cfg(not(unix))]
    {
        let cwd = cx.sb.solo();
        let workspace = cx.update(|_, cx| {
            kernel::workspace::Workspace::get(cx)
                .local_id()
                .workspace
                .clone()
        });
        let scope = kernel::calls::Scope::local(workspace);
        let opened = cx.update(|_, cx| scope.open_pty(cx, cwd.clone()));
        let pty = match cx.foreground_executor().block_test(opened) {
            kernel::calls::WriteOutcome::Confirmed(pty) => pty,
            other => panic!("Cannot open local hosted PTY: {other:?}"),
        };
        cx.update(|window, cx| {
            let session = Session::attach_hosted(cwd.clone(), scope, pty, cx).unwrap();
            let id = session.entity_id().as_u64();
            Terminals::global(cx).update(cx, |t, _| t.docked.push(session));
            let doc = kernel::doc::Doc::terminal(id, cwd.display().to_string());
            detached_app::panel::open_doc(doc, window, cx);
        });
        wait_until(cx, |cx| cx.find("terminal").is_some());
    }

    // Open a second terminal so the strip shows tabs with tooltips, then focus the first back.
    cx.click("terminal.new");
    wait_until(cx, |cx| sessions(cx) == 2);
    let (term, tab_id) = cx.update(|_, cx| {
        let term = Terminals::global(cx).read(cx).docked[0].clone();
        let s = term.read(cx);
        let (scope, pty) = s.host_target().expect("local hosted terminal");
        assert!(scope.id().is_local());
        #[cfg(unix)]
        assert!(pty.id.durable());
        let id = if pty.id.durable() {
            pty.id.as_u64()
        } else {
            term.entity_id().as_u64()
        };
        (
            term.clone(),
            gpui_kit::SharedString::from(format!("doc.terminal.{id}")),
        )
    });
    cx.click(tab_id.clone());
    #[cfg(unix)]
    let broker_pid = cx.update(|_, cx| {
        let pty_id = term.read(cx).pty_id().expect("durable PTY id");
        kernel::pty::Ptys::get(cx)
            .broker_pid(pty_id)
            .expect("broker pid")
    });
    #[cfg(unix)]
    assert!(detached_core::testutil::alive(broker_pid));

    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let s = term.read(cx);
            s.memory.is_some() && s.polling_memory()
        }) && cx
            .find(tab_id.clone())
            .and_then(|e| e.description().map(String::from))
            .is_some_and(|tip| tip.contains(" · ") && tip.ends_with(" MB"))
    });
    let label = cx
        .find(tab_id)
        .and_then(|e| e.label().map(String::from))
        .unwrap_or_default();
    assert!(
        !label.ends_with(" MB"),
        "live RSS must stay in tab tooltip, not title: {label}"
    );

    cx.leader("o");
    wait_until(cx, |cx| cx.find("today").is_some());
    wait_until(cx, |cx| cx.update(|_, cx| !term.read(cx).polling_memory()));

    cx.press("secondary-t");
    wait_until(cx, |cx| {
        cx.find("terminal").is_some() && cx.update(|_, cx| term.read(cx).polling_memory())
    });

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    wait_until(cx, |cx| sessions(cx) == 1);
    #[cfg(unix)]
    detached_core::testutil::eventually("broker exited", || {
        !detached_core::testutil::alive(broker_pid)
    });
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "tab.close"));
    wait_until(cx, |cx| sessions(cx) == 0);
}

#[gpui_kit::test]
fn first_click_on_unfocused_terminal_only_focuses_it(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, "echo keep-selection");
    wait_for_line(cx, "keep-selection");

    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.selectAll"));
    settle(cx);
    let selected =
        |cx: &mut VisualTestContext| session(cx, |s| s.term.lock().unwrap().selection_to_string());
    assert!(selected(cx).is_some_and(|t| t.contains("keep-selection")));

    let focus = session(cx, |s| s.focus.clone());
    cx.update(|w, cx| w.blur(cx));
    settle(cx);
    assert!(!cx.update(|w, _| focus.is_focused(w)));

    let (b, cell) = session(cx, |s| s.layout.unwrap());
    let at = point(b.origin.x + cell.width * 2., b.origin.y + cell.height * 0.5);
    let drag_end = point(at.x + cell.width * 4., at.y);
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(drag_end, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(drag_end, MouseButton::Left, Modifiers::none());
    settle(cx);

    assert!(cx.update(|w, _| focus.is_focused(w)));
    assert!(
        selected(cx).is_some_and(|t| t.contains("keep-selection")),
        "first click must focus without clearing or replacing selection"
    );

    // Once focused, a plain click clears the selection as usual.
    cx.simulate_click(at, Modifiers::none());
    settle(cx);
    assert!(selected(cx).is_none_or(|t| t.is_empty()));
}

#[gpui_kit::test]
fn terminal_font_size_keys_are_per_terminal_and_persist_across_restarts(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let first = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    cx.click("terminal.split.toggle");
    wait_until(cx, |cx| sessions(cx) == 2);
    let second = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[1].clone());

    let first_focus = cx.update(|_, cx| first.read(cx).focus.clone());
    cx.update(|w, cx| w.focus(&first_focus, cx));
    settle(cx);
    cx.update(|w, cx| w.render_frame(cx));
    let base_cell_h = cx.update(|_, cx| first.read(cx).layout.unwrap().1.height);
    let base_text_size = cx.settings(|s| s.text_size());

    cx.press("secondary-=");
    cx.press("secondary-=");
    cx.update(|w, cx| w.render_frame(cx));
    assert_eq!(cx.update(|_, cx| first.read(cx).font_offset()), 2);
    assert_eq!(cx.update(|_, cx| second.read(cx).font_offset()), 0);
    assert!(cx.update(|_, cx| first.read(cx).layout.unwrap().1.height) > base_cell_h);
    assert_eq!(cx.settings(|s| s.text_size()), base_text_size);

    cx.press("secondary--");
    assert_eq!(cx.update(|_, cx| first.read(cx).font_offset()), 1);

    // Reload ui_state from disk and open a fresh terminal in the same cwd to simulate restart.
    let dir = cx.sb.state.config_dir.clone();
    cx.update(|_, cx| {
        kernel::ui_state::flush(cx);
        kernel::ui_state::init(&dir, cx);
    });
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("ui.json")).unwrap()).unwrap();
    assert!(saved.get("terminal.font").is_some());

    cx.update(|w, cx| detached_app::dock::open("terminal", w, cx));
    wait_until(cx, |cx| sessions(cx) == 3);
    let restored = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[2].clone());
    assert_eq!(cx.update(|_, cx| restored.read(cx).font_offset()), 1);

    let restored_focus = cx.update(|_, cx| restored.read(cx).focus.clone());
    cx.update(|w, cx| w.focus(&restored_focus, cx));
    settle(cx);
    cx.press("secondary-0");
    assert_eq!(cx.update(|_, cx| restored.read(cx).font_offset()), 0);
}

#[gpui_kit::test]
fn ime_composition_blocks_escape_and_cmd_chords(cx: &mut TestAppContext) {
    use gpui_kit::EntityInputHandler;

    let cx = &mut open(cx);
    run(cx, "echo ime-ready");
    wait_for_line(cx, "ime-ready");

    cx.input("echo ime-");
    let session = cx.update(|_, cx| Terminals::global(cx).read(cx).docked[0].clone());
    cx.update(|window, cx| {
        session.update(cx, |s, cx| {
            s.replace_and_mark_text_in_range(None, "に", None, window, cx);
            assert_eq!(s.marked_text_range(window, cx), Some(0..1));
        });
    });

    cx.press("secondary-k");
    assert!(cx.find("palette").is_none());
    cx.update(|window, cx| {
        session.update(cx, |s, cx| {
            assert_eq!(
                s.marked_text_range(window, cx),
                Some(0..1),
                "app chord must not clear or leak during IME composition"
            );
        });
    });

    cx.press("escape");
    cx.update(|window, cx| {
        session.update(cx, |s, cx| {
            assert!(s.marked_text_range(window, cx).is_none());
        });
    });

    // If Escape leaked \x1b into the shell, the command line would break instead of printing ime-clean.
    run(cx, "clean");
    wait_for_line(cx, "ime-clean");
}

#[cfg(unix)]
#[gpui_kit::test]
fn osc52_clipboard_read_gets_an_empty_reply(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("from-clip".into()));
    run(
        cx,
        concat!(
            r"stty -echo -icanon min 1 time 0; printf '\033]52;c;?\007'; ",
            r#"reply=$(dd bs=1 count=8 2>/dev/null); stty echo icanon; "#,
            r#"test "$reply" = "$(printf '\033]52;c;\007')" && printf 'osc52-%s\n' ok"#,
        ),
    );
    wait_for_line(cx, "osc52-ok");
}

#[gpui_kit::test]
fn terminal_find_counts_steps_over_scrollback_and_restores_focus(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    // Split the needle across arguments so the echoed command line does not add extra matches.
    run(
        cx,
        os(
            "printf 'hit-%s-top\\n' mark; seq 1 120; printf 'hit-%s-end\\n' mark",
            "Write-Host ('hit-' + 'mark-top'); 1..120; Write-Host ('hit-' + 'mark-end')",
        ),
    );
    wait_for_line(cx, "hit-mark-end");
    assert!(!rows(cx).iter().any(|r| r.trim() == "hit-mark-top"));

    // Accessible text covers both scrollback and screen.
    let a11y_value = cx.find("terminal").unwrap().value().unwrap().to_string();
    assert!(a11y_value.contains("hit-mark-top"));
    assert!(a11y_value.contains("hit-mark-end"));

    let term_focus = session(cx, |s| s.focus.clone());
    assert!(cx.update(|w, _| term_focus.is_focused(w)));
    let grid_before = session(cx, |s| s.grid);

    cx.press("secondary-f");
    wait_until_or(
        cx,
        |cx| cx.find("terminal.find").is_some(),
        |cx| {
            format!(
                "term_focused={}, grid={:?}",
                cx.update(|w, _| term_focus.is_focused(w)),
                session(cx, |s| s.grid),
            )
        },
    );
    assert_reachable(cx, "terminal.find");
    assert_reachable(cx, "terminal.find.input");
    assert_eq!(session(cx, |s| s.grid), grid_before);
    assert!(!cx.update(|w, _| term_focus.is_focused(w)));

    let count = |cx: &mut VisualTestContext| {
        cx.find("terminal.find.count")
            .and_then(|e| e.label().map(str::to_owned))
    };
    cx.input("hit-mark");
    wait_until_or(
        cx,
        |cx| count(cx).as_deref() == Some("2 found"),
        |cx| {
            format!(
                "count={:?}, grid={:?}, before={grid_before:?}",
                count(cx),
                session(cx, |s| s.grid),
            )
        },
    );

    cx.press("enter");
    wait_until(cx, |cx| count(cx).as_deref() == Some("1 of 2"));

    cx.press("secondary-g");
    wait_until(cx, |cx| count(cx).as_deref() == Some("2 of 2"));
    wait_for_line(cx, "hit-mark-top");

    cx.press("shift-enter");
    wait_until(cx, |cx| count(cx).as_deref() == Some("1 of 2"));
    wait_for_line(cx, "hit-mark-end");

    cx.press("enter");
    wait_until(cx, |cx| count(cx).as_deref() == Some("2 of 2"));
    cx.press("secondary-shift-g");
    wait_until(cx, |cx| count(cx).as_deref() == Some("1 of 2"));

    // Refocus and select the query with Mod+F, then verify the No matches counter.
    cx.press("secondary-f");
    cx.input("zzz-no-such-match");
    wait_until(cx, |cx| count(cx).as_deref() == Some("No matches"));

    // Esc closes the find bar and returns focus to the terminal.
    cx.press("escape");
    wait_until(cx, |cx| cx.find("terminal.find").is_none());
    assert_eq!(session(cx, |s| s.grid), grid_before);
    assert!(cx.update(|w, _| term_focus.is_focused(w)));
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
}

#[gpui_kit::test]
fn terminal_find_opens_during_active_command_without_resizing(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(
        cx,
        os(
            "printf 'live-%s-hit\\n' find; read x; printf 'live-%s-done\\n' find",
            "Write-Host ('live-' + 'find-hit'); $null = Read-Host; Write-Host ('live-' + 'find-done')",
        ),
    );
    wait_for_line(cx, "live-find-hit");

    let term_focus = session(cx, |s| s.focus.clone());
    assert!(cx.update(|w, _| term_focus.is_focused(w)));
    let grid_before = session(cx, |s| s.grid);

    cx.press("secondary-f");
    wait_until(cx, |cx| cx.find("terminal.find").is_some());
    assert_reachable(cx, "terminal.find");
    assert_eq!(session(cx, |s| s.grid), grid_before);
    assert!(!cx.update(|w, _| term_focus.is_focused(w)));

    let count = |cx: &mut VisualTestContext| {
        cx.find("terminal.find.count")
            .and_then(|e| e.label().map(str::to_owned))
    };
    cx.input("live-find-hit");
    wait_until(cx, |cx| count(cx).as_deref() == Some("1 found"));

    cx.press("escape");
    wait_until(cx, |cx| cx.find("terminal.find").is_none());
    assert_eq!(session(cx, |s| s.grid), grid_before);
    assert!(cx.update(|w, _| term_focus.is_focused(w)));

    cx.press("enter");
    wait_for_line(cx, "live-find-done");
}

#[gpui_kit::test]
fn terminal_strip_hides_with_running_mark_resizes_expands_and_stands_under_whole_page_file(
    cx: &mut TestAppContext,
) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        let r = repo(sb, "api");
        sb.commit_files(&r, "init", [("a.rs", "fn a() {}\n")]);
        claude(sb, &detached_core::testutil::claude::fake());
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    let repo = cx.sb.path("repos/api");
    open_all(cx);
    cx.update(|_, cx| detached_app::chat::new_chat(repo.display().to_string(), cx));
    wait_until(cx, |cx| cx.find("chat.composer").is_some());

    // Opening via head button shows strip at ~1/3 height with its tab, no Mac · local.
    cx.click("mission.terminal");
    wait_until(cx, |cx| cx.find("terminal.strip").is_some());
    assert!(cx.find("terminal.scope").is_none());
    // The bar names the repository, and the screen stands right under that.
    let bar = cx.find("terminal.strip.bar").unwrap().bounds();
    let names = cx.update(|w, cx| {
        w.render_frame(cx);
        let tabs = w.within("terminal.tabs");
        let tabs = tabs.find_all_by_role(gpui_kit::Role::Tab);
        tabs.iter()
            .map(|t| t.label().unwrap_or_default().to_owned())
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["api"]);
    let screen = cx.find(("terminal.row", 0usize)).unwrap().bounds();
    assert!(screen.top() - bar.bottom() < px(12.), "{bar:?} {screen:?}");
    let initial_h = cx.find("terminal.strip").unwrap().bounds().size.height;
    assert!(
        initial_h >= px(160.) && initial_h <= px(360.),
        "starts near a third of center height: {initial_h:?}"
    );

    // Dragging the split grip remembers the height in ui_state.
    let grip = cx.update(|w, cx| {
        w.render_frame(cx);
        w.within("terminal.split").find("grip").bounds().center()
    });
    cx.update(|w, cx| w.drag(grip, point(grip.x, grip.y - px(80.)), cx));
    settle(cx);
    let dragged_h = cx.find("terminal.strip").unwrap().bounds().size.height;
    assert!(
        dragged_h > initial_h + px(50.),
        "{initial_h:?} -> {dragged_h:?}"
    );
    let saved = cx.update(|_, cx| kernel::ui_state::get::<f32>("size.terminal.height", cx));
    assert!(saved.is_some_and(|h| (px(h) - dragged_h).abs() <= px(4.)));

    // Expand gives the strip all of the center except the message box, and back.
    cx.click("terminal.expand");
    let expanded_h = cx.find("terminal.strip").unwrap().bounds().size.height;
    assert!(expanded_h > dragged_h + px(150.), "{expanded_h:?}");
    assert!(cx.find("chat.composer").is_some_and(|e| e.visible()));
    let typed = |cx: &mut VisualTestContext| {
        let focus = session(cx, |s| s.focus.clone());
        cx.update(|w, _| focus.is_focused(w))
    };
    assert!(typed(cx), "the keys stay with the terminal");
    cx.click("terminal.expand");
    assert!(typed(cx));
    let restored_h = cx.find("terminal.strip").unwrap().bounds().size.height;
    assert!((restored_h - dragged_h).abs() <= px(4.), "{restored_h:?}");

    // Hiding while a command runs marks the head button and keeps the command alive.
    // On Windows a command runs while the shell has a child.
    run(cx, os("sleep 60", "ping -n 60 127.0.0.1"));
    wait_until(cx, |cx| session(cx, Session::running));
    cx.click("terminal.hide");
    assert!(cx.find("terminal.strip").is_none());
    assert_eq!(sessions(cx), 1);
    assert!(cx.find("mission.terminal.running").is_some());

    cx.click("mission.terminal");
    assert!(cx.find("terminal.strip").is_some());
    assert!(cx.find("mission.terminal.running").is_none());
    assert!(session(cx, Session::running));

    // With a file on the whole page in a narrow window, the strip stands under the file.
    cx.simulate_resize(size(px(1100.), px(800.)));
    settle(cx);
    // An expanded one gives way to the file.
    cx.click("terminal.expand");
    cx.workspace(|w, cx| {
        w.show(
            kernel::doc::Doc::File(kernel::doc::Location {
                repo: repo.display().to_string(),
                rev: None,
                path: "a.rs".into(),
                line: None,
                doc: None,
            }),
            cx,
        )
    });
    settle(cx);
    assert!(cx.find("mission.chat").is_none());
    assert!(cx.find("mission.toChat").is_some());
    let file_b = cx.find("mission.panel.sheet").unwrap().bounds();
    let strip_b = cx.find("terminal.strip").unwrap().bounds();
    assert!(
        file_b.bottom() <= strip_b.top() + px(2.),
        "strip stands under whole-page file: {file_b:?} vs {strip_b:?}"
    );

    // It grows beside the message box, so the chat takes the page back.
    cx.click("terminal.expand");
    assert!(cx.find("mission.chat").is_some());
    assert!(cx.find("mission.panel.sheet").is_none());
    assert!(cx.find("terminal.strip").unwrap().bounds().size.height > strip_b.size.height);
    assert!(typed(cx));

    close_terminal(cx);
    if cx.find("closing").is_some() {
        cx.click("closing.go");
    }
    wait_until(cx, |cx| sessions(cx) == 0);
}

#[gpui_kit::test]
fn terminal_tabs_show_for_several_split_side_by_side_and_name_by_command_folder_or_manual(
    cx: &mut TestAppContext,
) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| drop(repo(sb, "api")));
    cx.simulate_resize(size(px(1400.), px(900.)));
    let repo_str = cx.sb.path("repos/api").display().to_string();
    open_all(cx);
    cx.click("mission.terminal");
    wait_until(cx, |cx| sessions(cx) == 1);
    assert!(cx.find("terminal.scope").is_none());

    // Tabs have folder names and full path tips.
    cx.click("terminal.new");
    wait_until(cx, |cx| sessions(cx) == 2);
    let second_id = cx.update(|_, cx| {
        let term = &Terminals::global(cx).read(cx).docked[1];
        term.read(cx)
            .host_target()
            .filter(|(scope, pty)| scope.id().is_local() && pty.id.durable())
            .map(|(_, pty)| pty.id.as_u64())
            .unwrap_or_else(|| term.entity_id().as_u64())
    });
    let tab_id = gpui_kit::SharedString::from(format!("doc.terminal.{second_id}"));
    let tab_label = |cx: &mut VisualTestContext| {
        cx.find(tab_id.clone())
            .and_then(|e| e.label().map(String::from))
    };
    assert_eq!(tab_label(cx).as_deref(), Some("api"));
    let tip = cx
        .find(tab_id.clone())
        .and_then(|e| e.description().map(String::from))
        .unwrap_or_default();
    assert!(tip.contains(&repo_str), "whole path in tip: {tip:?}");

    // The keys move the tab along the strip.
    let order = |cx: &mut VisualTestContext, id: &str| {
        cx.update(|w, cx| detached_app::actions::dispatch(w, cx, id));
        settle(cx);
        cx.find(tab_id.clone()).unwrap().bounds().left()
    };
    let second = cx.find(tab_id.clone()).unwrap().bounds().left();
    assert!(order(cx, "tab.moveLeft") < second);
    assert_eq!(order(cx, "tab.moveRight"), second);

    // The pointer drags it before the first one.
    cx.update(|w, cx| {
        let from = w.find(tab_id.clone()).bounds();
        let first = point(from.left() - from.size.width / 2., from.center().y);
        w.drag(from.center(), first, cx);
    });
    settle(cx);
    assert!(cx.find(tab_id.clone()).unwrap().bounds().left() < second);
    assert_eq!(order(cx, "tab.moveRight"), second);

    // Split puts two terminals side by side, and toggles back.
    cx.click("terminal.split.toggle");
    let visible_terms = |cx: &mut VisualTestContext| {
        cx.update(|w, cx| {
            w.render_frame(cx);
            w.find_all("terminal")
                .into_iter()
                .map(|e| e.bounds())
                .collect::<Vec<_>>()
        })
    };
    let panes = visible_terms(cx);
    assert_eq!(panes.len(), 2);
    assert!(
        panes[0].right() <= panes[1].left() + px(2.)
            || panes[1].right() <= panes[0].left() + px(2.),
        "two terminals side by side: {panes:?}"
    );
    let gap = (panes[0].size.width - panes[1].size.width).abs();
    assert!(gap <= px(2.), "halves: {panes:?}");
    cx.simulate_resize(size(px(720.), px(900.)));
    let panes = visible_terms(cx);
    assert!(
        panes[0].bottom() <= panes[1].top() + px(2.)
            || panes[1].bottom() <= panes[0].top() + px(2.),
        "one over the other: {panes:?}"
    );
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.click("terminal.split.toggle");
    assert_eq!(visible_terms(cx).len(), 1);

    // A running command names the tab; returning to prompt restores the folder name.
    let feed = |cx: &mut VisualTestContext, bytes: &[u8]| {
        cx.update(|_, cx| {
            let s = Terminals::global(cx).read(cx).docked[1].clone();
            s.read(cx).term.lock().unwrap().advance(bytes);
        });
    };
    feed(cx, b"\x1b]133;C\x07\x1b]2;bun dev\x07");
    wait_until(cx, |cx| tab_label(cx).as_deref() == Some("bun dev"));
    feed(cx, b"\x1b]133;D;0\x07\x1b]133;A\x07\x1b]2;\x07");
    wait_until(cx, |cx| tab_label(cx).as_deref() == Some("api"));

    // A manual rename wins even when a command runs.
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "terminal.rename"));
    settle(cx);
    cx.input("server");
    cx.press("enter");
    wait_until(cx, |cx| tab_label(cx).as_deref() == Some("server"));
    feed(cx, b"\x1b]133;C\x07\x1b]2;cargo test\x07");
    settle(cx);
    assert_eq!(tab_label(cx).as_deref(), Some("server"));
}

#[gpui_kit::test]
fn the_tab_of_the_terminal_in_sight_is_in_sight_in_a_narrow_strip(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        drop(repo(sb, "a-repository-with-a-name-longer-than-a-tab"));
        claude(sb, &detached_core::testutil::claude::fake());
    });
    cx.simulate_resize(size(px(1100.), px(800.)));
    let repo = cx
        .sb
        .path("repos/a-repository-with-a-name-longer-than-a-tab");
    open_all(cx);
    cx.update(|_, cx| detached_app::chat::new_chat(repo.display().to_string(), cx));
    cx.click("mission.terminal");
    wait_until(cx, |cx| sessions(cx) == 1);
    for n in [2, 3] {
        cx.click("terminal.new");
        wait_until(cx, |cx| sessions(cx) == n);
    }
    settle(cx);
    let strip = cx.find("terminal.tabs").unwrap().bounds();
    let tabs = cx.update(|w, cx| {
        w.render_frame(cx);
        let tabs = w.within("terminal.tabs");
        let tabs = tabs.find_all_by_role(gpui_kit::Role::Tab);
        tabs.iter().map(|t| t.bounds()).collect::<Vec<_>>()
    });
    assert!(
        tabs[0].left() < strip.left(),
        "{tabs:?} do not fit {strip:?}"
    );
    assert!(
        tabs[2].right() <= strip.right() + px(1.),
        "{tabs:?} in {strip:?}"
    );
}
