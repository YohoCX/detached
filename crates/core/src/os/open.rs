use std::path::Path;
#[cfg(unix)]
use std::process::Command;

use crate::error::Result;
use crate::owner::DisplayEnv;

/// Opens a file or folder with the system's default app (Finder, Explorer, the file manager), on
/// `display` where the system has several.
pub fn open_path(path: &Path, display: Option<&DisplayEnv>) -> Result<()> {
    path.metadata()?;
    Ok(open_detached(path, display)?)
}

#[cfg(target_os = "macos")]
fn open_detached(path: &Path, _: Option<&DisplayEnv>) -> std::io::Result<()> {
    use std::process::Stdio;

    let status = Command::new("/usr/bin/open")
        .arg("--")
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other(format!("open failed ({status})")));
    }
    Ok(())
}

#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
fn option_safe_path(path: &Path) -> std::ffi::OsString {
    use std::os::unix::ffi::OsStrExt;

    let raw = path.as_os_str();
    if raw.as_bytes().first() == Some(&b'-') {
        let mut safe = std::ffi::OsString::from("./");
        safe.push(raw);
        safe
    } else {
        raw.to_os_string()
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
fn wait_briefly(
    child: &mut std::process::Child,
    grace: std::time::Duration,
) -> std::io::Result<Option<std::process::ExitStatus>> {
    use std::time::{Duration, Instant};

    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = grace.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

#[cfg(any(all(unix, not(target_os = "macos")), all(test, unix)))]
fn run_detached_launchers(
    path: &Path,
    launchers: &[(&str, &[&str])],
    display: Option<&DisplayEnv>,
    grace: std::time::Duration,
) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;

    let safe = option_safe_path(path);
    let mut first_exit_err = None;
    let mut last_spawn_err = None;
    for &(program, args) in launchers {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .arg(&safe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        for (name, value) in display.iter().flat_map(|d| d.vars()) {
            if let Some(value) = value {
                cmd.env(name, value);
            }
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                last_spawn_err = Some(err);
                continue;
            }
        };
        match wait_briefly(&mut child, grace)? {
            Some(status) if status.success() => return Ok(()),
            Some(status) => {
                if first_exit_err.is_none() {
                    first_exit_err = Some(std::io::Error::other(format!(
                        "{program} failed ({status})"
                    )));
                }
            }
            None => {
                let _ = std::thread::Builder::new()
                    .name("open-reap".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
                return Ok(());
            }
        }
    }
    Err(first_exit_err
        .or(last_spawn_err)
        .unwrap_or_else(|| std::io::Error::other("no opener available")))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_detached(path: &Path, display: Option<&DisplayEnv>) -> std::io::Result<()> {
    let wsl = std::env::var_os("WSL_DISTRO_NAME").is_some();
    let launchers: &[(&str, &[&str])] = if wsl {
        &[("wslview", &[]), ("xdg-open", &[]), ("gio", &["open"])]
    } else {
        &[("xdg-open", &[]), ("gio", &["open"])]
    };
    run_detached_launchers(
        path,
        launchers,
        display,
        std::time::Duration::from_millis(250),
    )
}

#[cfg(windows)]
fn open_detached(path: &Path, _: Option<&DisplayEnv>) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe {
        CoInitializeEx(
            std::ptr::null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    let _com = ComGuard(hr >= 0);

    let wide: Vec<u16> = super::paths::strip_verbatim_drive(path)
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        nShow: SW_SHOWNORMAL,
        lpFile: wide.as_ptr(),
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn open_detached(_path: &Path, _: Option<&DisplayEnv>) -> std::io::Result<()> {
    Err(std::io::Error::other("opening paths is unsupported"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_path_reports_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let err = open_path(&dir.path().join("missing"), None).unwrap_err();
        assert!(matches!(
            err,
            crate::error::Error::Io(e) if e.kind() == std::io::ErrorKind::NotFound
        ));
    }

    #[cfg(unix)]
    #[test]
    fn option_safe_path_prefixes_leading_dash() {
        use std::ffi::OsStr;

        assert_eq!(option_safe_path(Path::new("-flag")), OsStr::new("./-flag"));
        assert_eq!(
            option_safe_path(Path::new("/tmp/-flag")),
            OsStr::new("/tmp/-flag")
        );
        assert_eq!(
            option_safe_path(Path::new("file.txt")),
            OsStr::new("file.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn detached_launchers_fall_back_on_immediate_failure_and_report_error() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        let grace = std::time::Duration::from_secs(2);

        run_detached_launchers(
            &target,
            &[
                ("sh", &["-c", "exit 1", "sh"]),
                ("sh", &["-c", "printf opened > \"$1\"", "sh"]),
            ],
            None,
            grace,
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "opened");

        let err = run_detached_launchers(
            &target,
            &[
                ("sh", &["-c", "exit 7", "sh"]),
                ("__detached_nonexistent_opener__", &[]),
            ],
            None,
            grace,
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert!(err.to_string().contains("sh failed"), "got: {err}");

        let err = run_detached_launchers(
            &target,
            &[("__detached_nonexistent_opener__", &[])],
            None,
            grace,
        )
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[test]
    fn a_file_opens_on_the_display_the_app_shows_on() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.txt");
        let display = DisplayEnv {
            x11_display: Some(":42".into()),
            ..Default::default()
        };
        run_detached_launchers(
            &target,
            &[("sh", &["-c", "printf %s \"$DISPLAY\" > \"$1\"", "sh"])],
            Some(&display),
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), ":42");
    }
}
