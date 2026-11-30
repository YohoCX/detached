mod common;

use common::*;
use detached_app::terminal::{Rgb, Session, Terminals};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Modifiers, MouseButton, Role, TestAppContext, VisualTestContext, point};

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
    let mut app = open_app_with(cx, layout);
    let solo = app.sb.solo().display().to_string();
    app.workspace(|w, cx| w.set_current(Some(solo), cx));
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

/// The command for the shell of this OS: sh, or PowerShell on Windows.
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
}

#[gpui_kit::test]
fn cmd_t_opens_a_terminal_below_and_refocuses_it(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
        claude(sb, &detached_core::testutil::claude::fake());
    });
    let repo = cx.sb.path("repos/api");
    cx.update(|_, cx| detached_app::chat::new_chat(repo.display().to_string(), cx));
    wait_until(cx, |cx| cx.find("chat.composer").is_some());
    cx.click("chat.input");
    cx.press("secondary-2");
    assert_eq!(
        cx.find("sessions.fold").unwrap().label(),
        Some("Hide sessions")
    );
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
            <= cx.find("terminal").unwrap().bounds().top()
    );

    cx.click("doc.session-overview");
    assert!(!focused(cx));
    cx.press("secondary-t");
    assert!(focused(cx));
    cx.press("secondary-2");
    assert_eq!(
        cx.find("sessions.fold").unwrap().label(),
        Some("Show sessions")
    );
    assert!(focused(cx));
    cx.press("secondary-t");
    assert!(focused(cx));
    assert_eq!(sessions(cx), 1);

    cx.click("doc.chat");
    cx.update(|w, cx| detached_app::actions::dispatch(w, cx, "session.switch"));
    assert_eq!(
        cx.find(("palette.row", 0usize)).unwrap().description(),
        Some("Chat")
    );
    assert_eq!(
        cx.find(("palette.row", 1usize)).unwrap().description(),
        Some("Terminal")
    );
    cx.press("secondary-2");
    assert!(focused(cx));
    assert!(cx.find("palette").is_none());
    assert_eq!(sessions(cx), 1);
}

#[cfg(unix)]
#[gpui_kit::test]
fn the_shell_starts_in_the_current_repo(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, "pwd -P");
    let solo = cx.sb.solo().canonicalize().unwrap();
    wait_for_line(cx, &solo.display().to_string());
}

#[gpui_kit::test]
fn the_session_outlives_the_panel_switching_to_the_log(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    run(cx, ANSWER);
    wait_for_line(cx, "answer-42");
    cx.press("secondary-9");
    assert!(cx.find("doc.log").is_some());
    let id = cx.update(|_, cx| {
        Terminals::global(cx).read(cx).docked[0]
            .entity_id()
            .as_u64()
    });
    cx.click(gpui_kit::SharedString::from(format!("doc.terminal.{id}")));
    assert!(rows(cx).iter().any(|r| r.trim() == "answer-42"));
    assert_eq!(sessions(cx), 1);
}

#[gpui_kit::test]
fn app_chords_go_to_the_shell_except_the_short_list(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    // Recent files and Go to Line stay in the terminal.
    cx.press("secondary-e");
    cx.press("secondary-l");
    assert!(cx.find("palette").is_none());
    // Cmd+9 still reaches the app.
    cx.press("secondary-9");
    assert!(cx.find("doc.log").is_some());
}

#[gpui_kit::test]
fn closing_a_terminal_pane_hands_input_to_the_adjacent_shell(cx: &mut TestAppContext) {
    let cx = &mut open(cx);
    let first = session(cx, |s| s.focus.clone());
    cx.update(|w, cx| {
        detached_app::actions::dispatch(w, cx, "pane.splitDown");
        detached_app::dock::open("terminal", w, cx);
    });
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
        s.term.lock().screen(|c| {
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
    let red = cx.update(|_, cx| detached_app::ui::theme(cx).ansi[1].to_rgb());
    let r = cells[0].fg.unwrap();
    let near = |a: u8, b: f32| (f32::from(a) - b * 255.).abs() <= 1.;
    assert!(near(r.r, red.r) && near(r.g, red.g) && near(r.b, red.b));
    assert_eq!(cells[1].fg, Some(Rgb { r: 1, g: 2, b: 3 }));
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
    session(cx, |s| s.term.lock().scroll(1000));
    assert!(rows(cx).iter().any(|r| r.trim() == "1"));
    cx.input("x");
    assert!(rows(cx).iter().any(|r| r.trim() == "300"));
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
    let id = cx.update(|_, cx| {
        Terminals::global(cx).read(cx).docked[0]
            .entity_id()
            .as_u64()
    });
    wait_until(cx, |cx| {
        let label = cx
            .find(gpui_kit::SharedString::from(format!("doc.terminal.{id}")))
            .and_then(|e| e.label().map(String::from));
        label.is_some_and(|l| l.ends_with(" MB"))
    });
}

#[gpui_kit::test]
fn a_missing_worktree_opens_the_terminal_in_the_workspace_folder(cx: &mut TestAppContext) {
    plain_shell();
    let cx = &mut open_app_with(cx, |sb| {
        repo(sb, "api");
    });
    let folder = cx.sb.state.get_settings().workspaces[0].folders[0].clone();
    std::fs::remove_dir_all(cx.sb.path("repos/api")).unwrap();
    cx.press("secondary-t");
    session(cx, |s| assert_eq!(s.cwd, std::path::Path::new(&folder)));
}
