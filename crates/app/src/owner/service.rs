#[cfg(unix)]
use detached_core::accounts::store::KeyringStatus;
use detached_core::error::{Error, Result};

pub const OWNER_IN_USE: i32 = 73;

const UNIT: &str = "detached.service";
#[cfg(unix)]
const READY: &str = "READY=1\nSTATUS=Running (checking Secret Service)";

#[cfg(target_os = "linux")]
pub fn starts_at_login() -> Result<Option<bool>> {
    let output = match std::process::Command::new("systemctl")
        .args(["--user", "is-enabled", UNIT])
        .output()
    {
        Ok(output) => output,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    parse_login_state(&String::from_utf8_lossy(&output.stdout))
}

fn parse_login_state(stdout: &str) -> Result<Option<bool>> {
    match stdout.trim() {
        "enabled" => Ok(Some(true)),
        "disabled" | "enabled-runtime" | "masked" | "masked-runtime" => Ok(Some(false)),
        "" | "not-found" => Ok(None),
        _ => Err(Error::Other(
            "Could not read detached.service startup status.".into(),
        )),
    }
}

/// Changes boot startup. The running owner keeps its socket until it exits.
#[cfg(target_os = "linux")]
pub fn set_start_at_login(enabled: bool) -> Result<()> {
    set_enabled(enabled, |program, args| {
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .map_err(|e| Error::Other(format!("{program}: {e}")))?;
        if output.status.success() {
            return Ok(());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(Error::Other(format!("{program}: {}", stderr.trim())))
    })
}

fn set_enabled(enabled: bool, run: impl Fn(&str, &[&str]) -> Result<()>) -> Result<()> {
    let action = if enabled { "enable" } else { "disable" };
    run("systemctl", &["--user", action, UNIT])?;
    if enabled {
        run("loginctl", &["enable-linger"])?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn start(cx: &mut gpui_kit::App) {
    use std::time::Duration;

    use detached_core::{accounts::store::keyring_status, secrets::prepare_host_key};
    use kernel::{blocking, core};

    struct Installer;
    impl kernel::update::HostInstaller for Installer {
        fn install(&self, version: &str, cancel: &detached_core::state::Cancel) -> Result<()> {
            detached_core::update::deb::install(version, cancel)
        }

        fn restart(&self) -> Result<()> {
            detached_core::update::deb::restart_service()
        }
    }
    kernel::update::serve_host(Installer, cx);

    if let Err(e) = notify(READY) {
        detached_core::logger::again("app", format!("systemd notification: {e}"));
    }
    let core = core(cx).clone();
    kernel::spawn(cx, async move |cx| {
        let mut previous = None;
        loop {
            let core = core.clone();
            let checked = cx.update(|cx| {
                blocking::run(cx, move || {
                    let status = keyring_status();
                    let key = (status == KeyringStatus::Available)
                        .then(|| prepare_host_key(&core))
                        .transpose();
                    (status, key.err().map(|e| e.to_string()))
                })
            });
            let current = checked.await;
            if previous.as_ref() != Some(&current) {
                let (status, key_error) = &current;
                let message = if key_error.is_some() {
                    "Running with an env store key error"
                } else {
                    status_text(*status)
                };
                if let Err(e) = notify(&format!("STATUS={message}")) {
                    detached_core::logger::again("app", format!("systemd notification: {e}"));
                }
                if *status != KeyringStatus::Available || key_error.is_some() {
                    let notice = key_error.as_deref().unwrap_or(message);
                    cx.update(|cx| kernel::activity::say(notice, true, cx));
                }
                previous = Some(current);
            }
            cx.background_executor()
                .timer(Duration::from_secs(30))
                .await;
        }
    })
    .detach();
}

#[cfg(unix)]
fn status_text(status: KeyringStatus) -> &'static str {
    match status {
        KeyringStatus::Available => "Running with Secret Service available",
        KeyringStatus::Locked => "Running with Secret Service locked. Unlock it on the host",
        KeyringStatus::Unavailable => "Running with Secret Service unavailable",
    }
}

#[cfg(target_os = "linux")]
fn notify(message: &str) -> std::io::Result<()> {
    match std::env::var_os("NOTIFY_SOCKET") {
        Some(socket) => notify_at(&socket, message),
        None => Ok(()),
    }
}

#[cfg(unix)]
fn notify_at(socket: &std::ffi::OsStr, message: &str) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixDatagram};

    #[cfg(target_os = "linux")]
    let address = match socket.as_encoded_bytes().strip_prefix(b"@") {
        Some(name) => SocketAddr::from_abstract_name(name)?,
        None => SocketAddr::from_pathname(socket)?,
    };
    #[cfg(not(target_os = "linux"))]
    let address = SocketAddr::from_pathname(socket)?;
    UnixDatagram::unbound()?.send_to_addr(message.as_bytes(), &address)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn boot_setup_enables_the_unit_before_linger_and_hides_missing_units() {
        assert_eq!(parse_login_state("enabled\n").unwrap(), Some(true));
        for state in ["disabled", "enabled-runtime", "masked", "masked-runtime"] {
            assert_eq!(parse_login_state(state).unwrap(), Some(false), "{state}");
        }
        for absent in ["", "  \n", "not-found\n"] {
            assert_eq!(parse_login_state(absent).unwrap(), None, "{absent:?}");
        }
        assert!(parse_login_state("static").is_err());

        let calls = RefCell::new(vec![]);
        let run = |program: &str, args: &[&str]| {
            calls
                .borrow_mut()
                .push(format!("{program} {}", args.join(" ")));
            Ok(())
        };
        set_enabled(true, run).unwrap();
        set_enabled(false, run).unwrap();
        assert_eq!(
            calls.into_inner(),
            [
                "systemctl --user enable detached.service",
                "loginctl enable-linger",
                "systemctl --user disable detached.service",
            ],
        );
        let refused = set_enabled(true, |program, _| {
            assert_eq!(program, "systemctl");
            Err(Error::Other("unit not found".into()))
        });
        assert_eq!(refused.unwrap_err().to_string(), "unit not found");
    }

    #[test]
    fn unit_starts_headless_and_restarts_failures_but_not_ownership_conflicts() {
        let unit = include_str!("../../../../packaging/detached.service");
        for line in [
            "Type=notify",
            "ExecStart=/usr/bin/detached --host-service",
            "Restart=on-failure",
            "KillMode=mixed",
            "WantedBy=default.target",
            &format!("RestartPreventExitStatus={OWNER_IN_USE}"),
        ] {
            assert!(unit.lines().any(|setting| setting == line), "{line}");
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_locked_or_missing_keyring_reports_a_running_host() {
        use std::os::unix::net::UnixDatagram;

        let dir = detached_core::testutil::socket_dir();
        let socket = dir.path().join("notify");
        let manager = UnixDatagram::bind(&socket).unwrap();
        manager.set_nonblocking(true).unwrap();
        let check = |sent: &str, want: &str| {
            notify_at(socket.as_os_str(), sent).unwrap();
            let mut buf = [0; 256];
            let n = manager.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], want.as_bytes());
        };
        check(READY, "READY=1\nSTATUS=Running (checking Secret Service)");
        for (status, expected) in [
            (
                KeyringStatus::Locked,
                "Running with Secret Service locked. Unlock it on the host",
            ),
            (
                KeyringStatus::Unavailable,
                "Running with Secret Service unavailable",
            ),
            (
                KeyringStatus::Available,
                "Running with Secret Service available",
            ),
        ] {
            check(
                &format!("STATUS={}", status_text(status)),
                &format!("STATUS={expected}"),
            );
        }
    }
}
