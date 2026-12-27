use std::time::Duration;

use crate::common::*;
use detached_app::terminal::{Rgb, Session, Terminals};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{Bounds, Pixels, TestAppContext, VisualTestContext, px};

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

fn sessions(cx: &mut VisualTestContext) -> usize {
    cx.update(|_, cx| Terminals::global(cx).read(cx).docked.len())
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
        let opened = cx.update(|_, cx| scope.open_pty(cx, cwd.clone(), None));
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
    wait_until(cx, |cx| {
        cx.update(|_, cx| {
            let all = &Terminals::global(cx).read(cx).docked;
            all.len() == 2 && all.iter().all(|s| s.read(cx).host_target().is_some())
        })
    });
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
