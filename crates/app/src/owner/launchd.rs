use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use detached_core::error::{Error, Result};
use detached_core::owner;
use detached_core::store::Tiers;
use plist::Value;
use tempfile::NamedTempFile;

const LABEL: &str = "com.w-devs.detached.host";
const TEMPLATE: &[u8] = include_bytes!("../../../../packaging/com.w-devs.detached.host.plist");

fn login_file() -> Result<PathBuf> {
    let home = std::env::home_dir().ok_or_else(|| Error::Other("No home directory.".into()))?;
    Ok(home
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist")))
}

pub fn starts_at_login() -> Result<bool> {
    Ok(login_file()?.try_exists()?)
}

fn write_agent(file: &mut NamedTempFile, launcher: &Path, tiers: &Tiers) -> Result<()> {
    // The CLI on PATH can be a symlink into the bundle.
    let exe = launcher.canonicalize()?.with_file_name("detached");
    if !exe.is_file() {
        return Err(Error::Other(format!(
            "Missing host executable at {}.",
            exe.display()
        )));
    }
    let mut plist = Value::from_reader_xml(TEMPLATE).map_err(io::Error::other)?;
    let dict = plist.as_dictionary_mut().expect("launch agent dictionary");
    let args = dict
        .get_mut("ProgramArguments")
        .and_then(Value::as_array_mut)
        .expect("host arguments");
    let path = |p: &Path| -> Result<Value> {
        std::path::absolute(p)?
            .to_str()
            .map(Value::from)
            .ok_or_else(|| Error::Other("launchd needs a UTF-8 path.".into()))
    };
    args[0] = path(&exe)?;
    dict.insert(
        "EnvironmentVariables".into(),
        Value::Dictionary(
            [
                ("DETACHED_CONFIG_DIR", path(&tiers.config)?),
                ("DETACHED_DATA_DIR", path(&tiers.data)?),
                ("DETACHED_CACHE_DIR", path(&tiers.cache)?),
            ]
            .into_iter()
            .collect(),
        ),
    );
    plist.to_writer_xml(file).map_err(io::Error::other)?;
    Ok(())
}

pub fn set_start_at_login(enabled: bool) -> Result<()> {
    configure_login(
        &login_file()?,
        enabled,
        &std::env::current_exe()?,
        &Tiers::detect()?,
    )
}

fn configure_login(path: &Path, enabled: bool, launcher: &Path, tiers: &Tiers) -> Result<()> {
    if !enabled {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        };
    }
    let dir = path.parent().expect("LaunchAgents directory");
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    write_agent(&mut file, launcher, tiers)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub fn host(action: &str) -> Result<String> {
    manage(
        action,
        Path::new("/bin/launchctl"),
        &format!("gui/{}", unsafe { libc::getuid() }),
        &std::env::current_exe()?,
        &Tiers::detect()?,
    )
}

fn manage(
    action: &str,
    launchctl: &Path,
    domain: &str,
    launcher: &Path,
    tiers: &Tiers,
) -> Result<String> {
    let target = format!("{domain}/{LABEL}");
    let run = |args: &[&str]| -> Result<Option<String>> {
        let out = Command::new(launchctl).args(args).output()?;
        if out.status.success() {
            return Ok(Some(String::from_utf8_lossy(&out.stdout).trim().to_owned()));
        }
        // launchctl distinguishes a missing service (113) from a missing login domain.
        if args[0] == "print" && out.status.code() == Some(113) {
            return Ok(None);
        }
        Err(Error::Other(format!(
            "launchctl {}: {} ({})",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim(),
            out.status
        )))
    };
    let inspect = || run(&["print", &target]);
    let job = inspect()?;
    let socket = owner::socket(&tiers.data);
    let conflict = || {
        Error::Other(
            "Another Detached owns this data directory. Quit it before starting the launchd host."
                .into(),
        )
    };
    match action {
        "status" => match job {
            Some(details) => Ok(details),
            None if owner::listener_pid(&socket)?.is_some() => {
                Ok("A standalone Detached owns this data directory.".into())
            }
            None => Ok("The launchd host is stopped.".into()),
        },
        "stop" if job.is_none() => Ok("The launchd host is stopped.".into()),
        "stop" => {
            run(&["bootout", &target])?;
            Ok("The launchd host is stopped.".into())
        }
        "start" => {
            if job.is_none() {
                if owner::listener_pid(&socket)?.is_some() && inspect()?.is_none() {
                    return Err(conflict());
                }
                let mut file = tempfile::Builder::new().suffix(".plist").tempfile()?;
                write_agent(&mut file, launcher, tiers)?;
                let boot = run(&[
                    "bootstrap",
                    domain,
                    file.path()
                        .to_str()
                        .ok_or_else(|| Error::Other("Invalid plist path.".into()))?,
                ]);
                if let Err(error) = boot
                    && inspect()?.is_none()
                {
                    return Err(error);
                }
            }
            let pid: u32 = run(&["kickstart", "-p", &target])?
                .unwrap_or_default()
                .parse()
                .map_err(|_| Error::Other("launchctl did not return a host PID.".into()))?;
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match owner::listener_pid(&socket)? {
                    Some(owner) if owner == pid => {
                        return Ok(format!("The launchd host is running (PID {pid})."));
                    }
                    Some(_) => return Err(conflict()),
                    None if Instant::now() >= deadline => return Err(Error::Other(
                        "The host did not open its owner socket. Check detached-cli host status."
                            .into(),
                    )),
                    None => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
        _ => Err(Error::Other("Expected host start, stop or status.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;

    #[test]
    fn login_and_current_session_are_independent_and_share_the_gui_owner() {
        let temp = tempfile::tempdir_in("/tmp").unwrap();
        let dir = temp.path();
        let tiers = Tiers {
            data: dir.join("data"),
            config: dir.join("config & settings"),
            cache: dir.join("cache"),
        };
        let exe = dir.join("Moved & renamed.app/Contents/MacOS/detached");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        fs::write(&exe, "").unwrap();
        let exe = exe.canonicalize().unwrap();
        let cli = exe.with_file_name("detached-cli");
        fs::write(&cli, "").unwrap();
        let link = dir.join("cli-on-path");
        std::os::unix::fs::symlink(cli, &link).unwrap();
        let login = dir.join("LaunchAgents").join(format!("{LABEL}.plist"));
        let ctl = dir.join("launchctl");
        fs::write(&ctl, format!(r#"#!/bin/sh
set -eu
cd "$(dirname "$0")"
target=gui/42/{LABEL}
case "$1" in
print) test "$2" = "$target"; test -e loaded.plist || exit 113; echo loaded ;;
bootstrap) test "$2" = gui/42; test ! -e loaded.plist; cp "$3" loaded.plist; ln -s "$PWD/listener" data/run/detached.sock ;;
kickstart) test "$2" = -p; test "$3" = "$target"; echo {} ;;
bootout) test "$2" = "$target"; rm loaded.plist data/run/detached.sock ;;
*) exit 1 ;;
esac
"#, std::process::id())).unwrap();
        fs::set_permissions(&ctl, fs::Permissions::from_mode(0o700)).unwrap();
        let host = |action| manage(action, &ctl, "gui/42", &link, &tiers);
        assert!(host("status").unwrap().contains("stopped"));
        let socket = owner::socket(&tiers.data);
        let gui = owner::bind(&socket).unwrap();
        assert!(host("status").unwrap().contains("standalone"));
        assert!(host("start").unwrap_err().to_string().contains("Quit it"));
        host("stop").unwrap();
        assert!(socket.exists());
        drop(gui);

        let _host = UnixListener::bind(dir.join("listener")).unwrap();
        assert!(host("start").unwrap().contains("running"));
        assert!(host("start").unwrap().contains("running"));
        assert_eq!(host("status").unwrap(), "loaded");
        assert!(!login.exists());

        configure_login(&login, true, &exe, &tiers).unwrap();
        let installed = Value::from_file(&login).unwrap();
        assert_eq!(
            installed,
            Value::from_file(dir.join("loaded.plist")).unwrap()
        );
        let job = installed.as_dictionary().unwrap();
        assert_eq!(job["Label"].as_string(), Some(LABEL));
        let args = job["ProgramArguments"].as_array().unwrap();
        assert_eq!(args.len(), 2);
        assert_eq!(args[0].as_string(), exe.to_str());
        assert_eq!(args[1].as_string(), Some("--host-service"));
        assert_eq!(job["RunAtLoad"].as_boolean(), Some(true));
        assert_eq!(
            job["KeepAlive"].as_dictionary().unwrap()["Crashed"].as_boolean(),
            Some(true)
        );
        let vars = job["EnvironmentVariables"].as_dictionary().unwrap();
        assert_eq!(
            vars["DETACHED_CONFIG_DIR"].as_string(),
            tiers.config.to_str()
        );
        assert_eq!(vars["DETACHED_DATA_DIR"].as_string(), tiers.data.to_str());
        assert_eq!(vars["DETACHED_CACHE_DIR"].as_string(), tiers.cache.to_str());

        host("stop").unwrap();
        assert!(host("status").unwrap().contains("stopped"));
        assert!(login.exists());
        for _ in 0..2 {
            configure_login(&login, false, &exe, &tiers).unwrap();
        }
        assert!(!login.exists());
    }
}
