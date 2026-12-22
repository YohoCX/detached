use std::path::Path;

use super::super::session::SCROLLBACK;
use super::*;

#[test]
fn snapshot_restores_cells_modes_and_unfinished_sequences() {
    let mut host = Term::new(Some(pty::Io::new().input()), None).unwrap();
    host.advance(b"history\x1b[?1049h\x1b[?2004h\x1b[2;4Hrestored\x1b[5;");
    let snapshot = host.snapshot().unwrap();
    let mut viewer = Term::new(None, None).unwrap();
    viewer.restore(&snapshot, pty::INITIAL_SIZE.into()).unwrap();
    assert!(viewer.mode().alt_screen && viewer.mode().bracketed_paste);
    viewer.advance(b"9HX");
    let mut restored = false;
    let mut cursor_move = false;
    viewer.screen(|cell| {
        restored |= cell.row == 1 && cell.col == 3 && cell.text == "r";
        cursor_move |= cell.row == 4 && cell.col == 8 && cell.text == "X";
    });
    assert!(restored && cursor_move);
}

#[test]
fn write_pty_ignores_null_and_empty_slices() {
    let term = Term::new(Some(pty::Io::new().input()), None).unwrap();
    let ud = (&*term.listener as *const Listener).cast_mut().cast();
    write_pty(null_mut(), null_mut(), null(), 0);
    write_pty(null_mut(), ud, null(), 0);
    write_pty(null_mut(), ud, null(), 4);
    write_pty(null_mut(), ud, b"x".as_ptr(), 0);
}

#[test]
fn scrollback_byte_cap_is_unlimited_and_line_limit_applies() {
    let mut term = Term::new(None, None).unwrap();
    let mut max_bytes = 0usize;
    let mut max_lines = 0usize;
    // SAFETY: live handle and usize out pointers matching terminal.h.
    let (bytes_rc, lines_rc) = unsafe {
        (
            ghostty_terminal_get(term.t, data::SCROLLBACK_MAX_BYTES, out(&mut max_bytes)),
            ghostty_terminal_get(term.t, data::SCROLLBACK_MAX_LINES, out(&mut max_lines)),
        )
    };
    assert_ne!(
        bytes_rc, OK,
        "SCROLLBACK_MAX_BYTES should be unlimited (GHOSTTY_NO_VALUE)"
    );
    assert_eq!(lines_rc, OK);
    assert_eq!(max_lines, SCROLLBACK);

    // Emit more than the default 10 KB cap (300 lines * ~60 bytes > 18 KB) and ensure line 1 survives.
    let pad = "x".repeat(50);
    for i in 1..=300 {
        term.advance(format!("L{i:03}-{pad}\r\n").as_bytes());
    }
    term.scroll(1000);
    let mut text = String::new();
    term.screen(|c| text.push_str(c.text));
    assert!(text.contains("L001-"));
}

#[test]
fn prompt_redraw_on_resize_leaves_one_prompt() {
    const LINE: &str = "user@host ~/work/project/example/with/a/long/path (feature-branch) ";
    let first_line = |cols: usize| {
        if cols >= LINE.len() {
            LINE.to_owned()
        } else {
            format!("…{}", &LINE[LINE.len() - (cols - 1)..])
        }
    };
    let screen_lines = |term: &mut Term| -> Vec<String> {
        let mut rows: Vec<String> = Vec::new();
        term.screen(|c| {
            if rows.len() <= c.row {
                rows.resize_with(c.row + 1, String::new);
            }
            rows[c.row].push_str(c.text);
        });
        rows.into_iter()
            .map(|r| r.trim_end().to_owned())
            .filter(|r| !r.is_empty())
            .collect()
    };

    let mut term = Term::new(None, None).unwrap();
    term.resize(Grid { cols: 80, rows: 12 }, 8, 16);
    assert_eq!(term.shell_running(), None);
    let prompt = format!(
        "\x1b[K\x1b]133;A\x1b\\{}\r\n$ \x1b]133;B\x1b\\\x1b[K\r\x1b[2C",
        first_line(80)
    );
    term.advance(prompt.as_bytes());
    assert_eq!(
        screen_lines(&mut term),
        vec![first_line(80).trim_end().to_owned(), "$".to_owned()]
    );

    for cols in [50usize, 40, 60, 80] {
        term.resize(Grid { cols, rows: 12 }, 8, 16);
        let redraw = format!(
            "\r\x1b[A\x1b[K\x1b]133;A\x1b\\{}\r\n$ \x1b]133;B\x1b\\\x1b[J\r\x1b[2C",
            first_line(cols)
        );
        term.advance(redraw.as_bytes());
        assert_eq!(
            screen_lines(&mut term),
            vec![first_line(cols).trim_end().to_owned(), "$".to_owned()],
            "cols={cols}"
        );
    }
}

#[test]
fn osc133_and_osc7_track_running_cwd_and_snapshot_restore() {
    let mut host = Term::new(Some(pty::Io::new().input()), None).unwrap();
    host.set_hostname("dev-box".into());
    assert_eq!(host.shell_running(), None);
    assert_eq!(host.cwd(), None);

    host.advance(b"\x1b]7;file://dev-box/tmp/my%20dir\x07\x1b]133;A\x07$ \x1b]133;B\x07");
    assert_eq!(host.shell_running(), Some(false));
    assert_eq!(
        host.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );

    // Foreign SSH host is ignored while keeping the last accepted directory.
    host.advance(b"\x1b]7;file://other-box/etc\x07");
    assert_eq!(
        host.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );

    host.advance(b"\x1b]133;C\x07");
    assert_eq!(host.shell_running(), Some(true));

    // Command end stays running until the next prompt starts.
    host.advance(b"\x1b]133;D;0\x07");
    assert_eq!(host.shell_running(), Some(true));

    host.advance(b"\x1b]133;A\x07$ ");
    assert_eq!(host.shell_running(), Some(false));

    // Snapshot restores pwd and prompt position for a viewer with matching hostname.
    let snapshot = host.snapshot().unwrap();
    let mut viewer = Term::new(None, None).unwrap();
    if let Some(local) = pty::hostname().filter(|h| !h.eq_ignore_ascii_case("localhost")) {
        viewer.advance(format!("\x1b]7;file://{local}/tmp/foreign\x07").as_bytes());
        assert_eq!(viewer.cwd(), None);
    }
    viewer.set_hostname("dev-box".into());
    viewer.restore(&snapshot, pty::INITIAL_SIZE.into()).unwrap();
    assert_eq!(
        viewer.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );
    assert_eq!(viewer.shell_running(), Some(false));

    // A viewer restoring before `Event::Ready` delivers the hostname picks up cwd once set.
    let mut deferred = Term::new(None, None).unwrap();
    deferred
        .restore(&snapshot, pty::INITIAL_SIZE.into())
        .unwrap();
    assert_eq!(deferred.cwd(), None);
    deferred.set_hostname("dev-box".into());
    assert_eq!(
        deferred.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );

    // RIS clears prompt state while leaving the last accepted cwd intact, including in snapshots.
    host.advance(b"\x1bc");
    assert_eq!(host.shell_running(), None);
    assert_eq!(
        host.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );
    let after_ris = host.snapshot().unwrap();
    let mut ris_viewer = Term::new(None, None).unwrap();
    ris_viewer.set_hostname("dev-box".into());
    ris_viewer
        .restore(&after_ris, pty::INITIAL_SIZE.into())
        .unwrap();
    assert_eq!(ris_viewer.shell_running(), None);
    assert_eq!(
        ris_viewer.cwd().map(PathBuf::as_path),
        Some(Path::new("/tmp/my dir"))
    );
}

#[test]
fn the_cursor_is_a_blinking_bar_until_the_program_says_otherwise() {
    let mut term = Term::new(None, None).unwrap();
    let mut after = |bytes: &[u8]| {
        term.advance(bytes);
        let mut cursor = None;
        term.screen(|c| cursor = cursor.or(c.cursor));
        cursor.map(|c| (c.row, c.col, c.shape, c.blinks))
    };
    assert_eq!(after(b"ab"), Some((0, 2, Shape::Bar, true)));
    assert_eq!(after(b"\x1b[2 q"), Some((0, 2, Shape::Block, false)));
    assert_eq!(after(b"\x1b[3 q"), Some((0, 2, Shape::Underline, true)));
    assert_eq!(after(b"\x1b[0 q"), Some((0, 2, Shape::Bar, true)));
    assert_eq!(after(b"\x1b[?25l"), None);
    assert_eq!(
        after("\x1b[?25h\r\n中\x08".as_bytes()),
        Some((1, 0, Shape::Bar, true))
    );
}

#[test]
fn a_viewer_gets_the_cursor_of_the_host() {
    let mut host = Term::new(Some(pty::Io::new().input()), None).unwrap();
    let shape = |term: &mut Term| {
        let mut shape = None;
        term.screen(|c| shape = shape.or(c.cursor.map(|c| c.shape)));
        shape
    };
    for (set, shown) in [(&b""[..], Shape::Bar), (b"\x1b[2 q", Shape::Block)] {
        host.advance(set);
        let mut viewer = Term::new(None, None).unwrap();
        let snapshot = host.snapshot().unwrap();
        viewer.restore(&snapshot, pty::INITIAL_SIZE.into()).unwrap();
        assert_eq!(shape(&mut viewer), Some(shown));
    }
}
