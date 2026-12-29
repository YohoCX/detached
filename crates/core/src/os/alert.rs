//! A system dialog for failures before a window exists.

/// Whether a startup failure should open a system dialog instead of stderr alone.
pub fn should_alert(headless: bool, is_terminal: bool) -> bool {
    !headless && !is_terminal
}

/// Shows an error dialog using the platform's own UI; best-effort when no helper is installed.
pub fn alert(title: &str, message: &str) {
    show(title, message);
}

#[cfg(target_os = "macos")]
fn show(title: &str, message: &str) {
    let _ = try_alerts(&[&[
        "/usr/bin/osascript",
        "-e",
        "on run argv",
        "-e",
        "display alert (item 1 of argv) message (item 2 of argv) as critical",
        "-e",
        "end run",
        "--",
        title,
        message,
    ]]);
}

#[cfg(all(unix, not(target_os = "macos")))]
fn show(title: &str, message: &str) {
    let title_flag = format!("--title={title}");
    let text_flag = format!("--text={message}");
    let _ = try_alerts(&[
        &["zenity", "--error", "--no-markup", &title_flag, &text_flag],
        &["kdialog", "--title", title, "--error", message],
        &["notify-send", "-u", "critical", "--", title, message],
    ]);
}

#[cfg(windows)]
fn show(title: &str, message: &str) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let wide = |s: &str| OsStr::new(s).encode_wide().chain([0]).collect::<Vec<u16>>();
    let (title, message) = (wide(title), wide(message));
    // SAFETY: `title` and `message` are NUL-terminated UTF-16 buffers valid for this call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(any(unix, windows)))]
fn show(_: &str, _: &str) {}

#[cfg(unix)]
fn try_alerts(commands: &[&[&str]]) -> bool {
    use std::process::{Command, Stdio};

    for cmd in commands {
        let Some((program, args)) = cmd.split_first() else {
            continue;
        };
        let ok = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_only_when_interactive_without_a_terminal() {
        assert!(should_alert(false, false));
        assert!(!should_alert(false, true));
        assert!(!should_alert(true, false));
        assert!(!should_alert(true, true));
    }

    #[cfg(unix)]
    #[test]
    fn alert_helpers_fall_back_and_preserve_special_characters() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("alert.txt");
        let out_str = out.to_str().unwrap();
        let message = "Can't start: \"old\" owner\n--quit first";

        assert!(try_alerts(&[
            &["__detached_no_such_alert_helper__"],
            &["sh", "-c", "exit 1"],
            &[
                "sh",
                "-c",
                "printf '%s|%s' \"$2\" \"$3\" > \"$1\"",
                "sh",
                out_str,
                "Detached",
                message,
            ],
            &["sh", "-c", "printf overwritten > \"$1\"", "sh", out_str],
        ]));
        assert_eq!(
            std::fs::read_to_string(&out).unwrap(),
            format!("Detached|{message}")
        );
        assert!(!try_alerts(&[&["__detached_no_such_alert_helper__"]]));
    }
}
