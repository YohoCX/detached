use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::error::{Error, Result};
use crate::os;
use crate::owner;
use crate::store::Tiers;
use tempfile::NamedTempFile;

const LABEL: &str = "com.w-devs.detached.host";

pub(crate) fn kickstart_args() -> [String; 3] {
    [
        "/bin/launchctl".into(),
        "kickstart".into(),
        format!("gui/{}/{LABEL}", os::uid()),
    ]
}

fn login_file() -> Result<PathBuf> {
    let home = std::env::home_dir().ok_or_else(|| Error::Other("No home directory.".into()))?;
    Ok(home
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist")))
}

pub fn starts_at_login() -> Result<bool> {
    Ok(login_file()?.try_exists()?)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn format_plist(exe: &str, config: &str, data: &str, cache: &str) -> String {
    let (exe, config, data, cache) = (
        xml_escape(exe),
        xml_escape(config),
        xml_escape(data),
        xml_escape(cache),
    );
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>{LABEL}</string>\n\
         \t<key>AssociatedBundleIdentifiers</key>\n\
         \t<string>com.w-devs.detached</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{exe}</string>\n\
         \t\t<string>--host-service</string>\n\
         \t</array>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         \t<key>KeepAlive</key>\n\
         \t<dict>\n\
         \t\t<key>Crashed</key>\n\
         \t\t<true/>\n\
         \t</dict>\n\
         \t<key>EnvironmentVariables</key>\n\
         \t<dict>\n\
         \t\t<key>DETACHED_CONFIG_DIR</key>\n\
         \t\t<string>{config}</string>\n\
         \t\t<key>DETACHED_DATA_DIR</key>\n\
         \t\t<string>{data}</string>\n\
         \t\t<key>DETACHED_CACHE_DIR</key>\n\
         \t\t<string>{cache}</string>\n\
         \t</dict>\n\
         </dict>\n\
         </plist>\n"
    )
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
    let path = |p: &Path| -> Result<String> {
        std::path::absolute(p)?
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| Error::Other("launchd needs a UTF-8 path.".into()))
    };
    let xml = format_plist(
        &path(&exe)?,
        &path(&tiers.config)?,
        &path(&tiers.data)?,
        &path(&tiers.cache)?,
    );
    file.write_all(xml.as_bytes())?;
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
        &format!("gui/{}", os::uid()),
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
        let installed = fs::read_to_string(&login).unwrap();
        assert_eq!(
            installed,
            fs::read_to_string(dir.join("loaded.plist")).unwrap()
        );
        assert!(
            Command::new("/usr/bin/plutil")
                .args(["-lint", "-s"])
                .arg(&login)
                .status()
                .unwrap()
                .success()
        );
        let real_dir = dir.canonicalize().unwrap();
        assert!(installed.contains(&format!("<key>Label</key>\n\t<string>{LABEL}</string>")));
        assert!(installed.contains(
            "<key>AssociatedBundleIdentifiers</key>\n\t<string>com.w-devs.detached</string>"
        ));
        assert!(installed.contains(&format!(
            "<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}/Moved &amp; renamed.app/Contents/MacOS/detached</string>\n\t\t<string>--host-service</string>\n\t</array>",
            real_dir.display()
        )));
        assert!(installed.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(installed.contains(
            "<key>KeepAlive</key>\n\t<dict>\n\t\t<key>Crashed</key>\n\t\t<true/>\n\t</dict>"
        ));
        assert!(installed.contains(&format!(
            "<key>DETACHED_CONFIG_DIR</key>\n\t\t<string>{}/config &amp; settings</string>",
            dir.display()
        )));
        assert!(installed.contains(&format!(
            "<key>DETACHED_DATA_DIR</key>\n\t\t<string>{}/data</string>",
            dir.display()
        )));
        assert!(installed.contains(&format!(
            "<key>DETACHED_CACHE_DIR</key>\n\t\t<string>{}/cache</string>",
            dir.display()
        )));

        host("stop").unwrap();
        assert!(host("status").unwrap().contains("stopped"));
        assert!(login.exists());
        for _ in 0..2 {
            configure_login(&login, false, &exe, &tiers).unwrap();
        }
        assert!(!login.exists());
    }

    #[test]
    fn xml_escape_escapes_special_characters() {
        assert_eq!(
            xml_escape(r#"a & b < c > d "e" 'f'"#),
            "a &amp; b &lt; c &gt; d &quot;e&quot; &apos;f&apos;"
        );
    }
}
