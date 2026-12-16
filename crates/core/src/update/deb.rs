use std::fs::OpenOptions;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::{sync::mpsc, thread, time::Duration};

use semver::Version;

use super::{Release, download};
use crate::error::{Error, Result};
use crate::state::Cancel;

pub fn install(version: &str, cancel: &Cancel) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let mut child = Command::new("/usr/bin/sudo")
        .args(["-k", "-n", "--", "/usr/bin/detached-cli", "host-update"])
        .current_dir("/")
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Other(format!("Starting the admin-enabled Debian updater: {e}")))?;
    let mut input = child.stdin.take().expect("piped installer stdin");
    let sent = writeln!(input, "{version}");
    // Closing stdin cancels preparation without signalling dpkg.
    let output = thread::scope(|scope| {
        let (done, wait) = mpsc::channel();
        scope.spawn(move || {
            while !cancel.load(Ordering::Relaxed) {
                if !matches!(
                    wait.recv_timeout(Duration::from_millis(100)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
            drop(input);
        });
        let output = child.wait_with_output();
        let _ = done.send(());
        output
    })?;
    if output.status.code() == Some(2) && cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if !output.status.success() {
        return Err(Error::Other(format!(
            "Debian update failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    sent?;
    Ok(())
}

pub fn restart_service() -> Result<()> {
    super::run(Command::new("/usr/bin/systemctl").args([
        "--user",
        "--no-block",
        "restart",
        "detached.service",
    ]))
}

pub fn run_as_admin() -> Result<()> {
    #[cfg(unix)]
    // SAFETY: geteuid has no inputs or side effects.
    let root = unsafe { libc::geteuid() } == 0;
    #[cfg(not(unix))]
    let root = false;
    if !root {
        return Err(Error::Other(
            "The Debian updater requires admin access".into(),
        ));
    }
    let mut requested = String::new();
    io::stdin().lock().take(129).read_line(&mut requested)?;
    let expected = requested
        .strip_suffix('\n')
        .and_then(|s| Version::parse(s).ok())
        .ok_or_else(|| Error::Other("Expected a Detached release version".into()))?;
    let cancel = Cancel::default();
    let watch = cancel.clone();
    thread::spawn(move || {
        let _ = io::stdin().lock().read_exact(&mut [0]);
        watch.store(true, Ordering::Relaxed);
    });
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/run/detached-update.lock")?;
    lock.try_lock()
        .map_err(|e| Error::Other(format!("Locking the Debian updater: {e}")))?;

    let installed = installed_deb()?;
    let release = super::check_deb(super::LATEST, "0.0.0", super::PUBLIC_KEY)?
        .ok_or_else(|| Error::Other("No signed Detached Debian release is available".into()))?;
    let dir = tempfile::tempdir_in("/var/tmp")?;
    install_verified(
        &expected,
        &installed,
        &release,
        super::PUBLIC_KEY,
        dir.path(),
        &cancel,
        |path| {
            let metadata = package_output("/usr/bin/dpkg-deb")
                .args([
                    "--show",
                    "--showformat=${Package}\t${Version}\t${Architecture}",
                ])
                .arg(path)
                .output()?;
            let value = format!("detached\t{expected}\t{}", installed.architecture);
            if !metadata.status.success()
                || String::from_utf8_lossy(&metadata.stdout).trim() != value
            {
                return Err(Error::Other("Unexpected Detached .deb metadata".into()));
            }
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            super::run(
                package_output("/usr/bin/dpkg")
                    .args(["--refuse-downgrade", "--install"])
                    .arg(path),
            )?;
            let installed = installed_deb()?;
            if installed.configured && installed.version == expected {
                Ok(())
            } else {
                Err(Error::Other(
                    "dpkg did not configure the confirmed Detached version".into(),
                ))
            }
        },
    )
}

fn package_output(program: &str) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .current_dir("/")
        .stdin(Stdio::null());
    cmd
}

fn installed_deb() -> Result<Installed> {
    let output = package_output("/usr/bin/dpkg-query")
        .args([
            "--show",
            "--showformat=${Status}\t${Version}\t${Architecture}",
            "detached",
        ])
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let fields: Vec<_> = text.trim().split('\t').collect();
    match fields.as_slice() {
        [status, version, architecture] if output.status.success() => Ok(Installed {
            configured: status.ends_with(" ok installed"),
            version: Version::parse(version).map_err(|e| Error::Other(e.to_string()))?,
            architecture: (*architecture).into(),
        }),
        _ => Err(Error::Other(
            "Cannot read the installed Detached .deb version".into(),
        )),
    }
}

struct Installed {
    version: Version,
    configured: bool,
    architecture: String,
}

fn install_verified(
    expected: &Version,
    installed: &Installed,
    release: &Release,
    key: &str,
    dir: &Path,
    cancel: &Cancel,
    install: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    if &release.version != expected
        || expected < &installed.version
        || (expected == &installed.version && installed.configured)
    {
        return Err(Error::Other(
            "The confirmed release is no longer an upgrade for the installed .deb".into(),
        ));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    let package = download(release, key, dir, cancel, &|_| {})?;
    install(&package)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::update::check_deb;
    use crate::update::testutil::{Server, keys};

    #[test]
    fn only_the_confirmed_newer_verified_package_reaches_the_package_manager() {
        let (key, sign) = keys();
        let server = Server::start(&sign, "2.0.0", b"package", &sign(b"package"));
        let release = check_deb(&server.base, "1.0.0", &key).unwrap().unwrap();
        let mut installed = Installed {
            version: Version::new(1, 0, 0),
            configured: true,
            architecture: "amd64".into(),
        };
        let dir = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let calls = Cell::new(0);
        let install = |path: &Path| {
            assert_eq!(std::fs::read(path).unwrap(), b"package");
            calls.set(calls.get() + 1);
            Ok(())
        };
        let expected = Version::new(2, 0, 0);
        let run = |expected: &Version, installed: &Installed| {
            install_verified(
                expected,
                installed,
                &release,
                &key,
                dir.path(),
                &cancel,
                install,
            )
        };
        assert!(run(&Version::new(3, 0, 0), &installed).is_err());
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(run(&expected, &installed), Err(Error::Cancelled)));
        cancel.store(false, Ordering::Relaxed);
        server.put("/package", b"tampered");
        assert!(
            run(&expected, &installed)
                .unwrap_err()
                .to_string()
                .starts_with("signature: ")
        );
        assert_eq!(calls.get(), 0);
        server.put("/package", b"package");
        run(&expected, &installed).unwrap();
        installed.version = expected.clone();
        assert!(run(&expected, &installed).is_err());
        installed.configured = false;
        run(&expected, &installed).unwrap();
        installed.version = Version::new(3, 0, 0);
        assert!(run(&expected, &installed).is_err());
        assert_eq!(calls.get(), 2);
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }
}
