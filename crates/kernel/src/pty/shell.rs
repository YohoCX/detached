//! Shell integration staging and launch hooks for zsh, bash and fish.

#[cfg(unix)]
use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::io::{self, Write as _};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(unix)]
use detached_core::proc::pty::CommandBuilder;

#[derive(Clone, Copy)]
pub struct ShellScripts {
    pub zsh: &'static str,
    pub bash: &'static str,
    pub fish: &'static str,
}

/// Raw OS hostname (keeping `.local` on macOS so OSC 7 matches `$HOST`/`$HOSTNAME`/`$hostname`).
pub fn hostname() -> Option<String> {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn gethostname(name: *mut std::ffi::c_char, len: usize) -> std::ffi::c_int;
        }
        let mut buf = [0 as std::ffi::c_char; 256];
        // SAFETY: `buf` is valid for `buf.len()` bytes.
        if unsafe { gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
            return None;
        }
        buf[buf.len() - 1] = 0;
        // SAFETY: `buf` is NUL-terminated.
        unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    }
    #[cfg(not(unix))]
    {
        detached_core::os::host_name()
    }
}

#[cfg(unix)]
pub(super) const USER_ZDOTDIR: &str = "DETACHED_USER_ZDOTDIR";
#[cfg(unix)]
pub(super) const BASH_LOGIN: &str = "DETACHED_BASH_LOGIN";
#[cfg(unix)]
const XDG_DATA_DEFAULT: &str = "/usr/local/share:/usr/share";
#[cfg(unix)]
const INTERACTIVE_ARGS: [&str; 6] = ["-l", "-i", "-il", "-li", "--login", "--interactive"];
#[cfg(unix)]
const BASH_LOGIN_ARGS: [&str; 4] = ["-l", "-il", "-li", "--login"];

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shell {
    Zsh,
    Bash { login: bool },
    Fish,
}

#[cfg(unix)]
pub(super) fn integrated_shell(cmd: &CommandBuilder) -> Option<Shell> {
    if cmd.is_default_prog() {
        let program = cmd.get_shell();
        let raw = Path::new(&program).file_name()?.to_str()?;
        let name = raw.strip_prefix('-').unwrap_or(raw);
        return match name {
            "zsh" => Some(Shell::Zsh),
            "bash" => Some(Shell::Bash { login: true }),
            "fish" => Some(Shell::Fish),
            _ => None,
        };
    }
    let (program, args) = cmd.get_argv().split_first()?;
    let raw = Path::new(program).file_name()?.to_str()?;
    if !args
        .iter()
        .all(|a| a.to_str().is_some_and(|s| INTERACTIVE_ARGS.contains(&s)))
    {
        return None;
    }
    let login_prefix = raw.starts_with('-');
    let name = raw.strip_prefix('-').unwrap_or(raw);
    match name {
        "zsh" => Some(Shell::Zsh),
        "bash" => Some(Shell::Bash {
            login: login_prefix
                || args
                    .iter()
                    .any(|a| a.to_str().is_some_and(|s| BASH_LOGIN_ARGS.contains(&s))),
        }),
        "fish" => Some(Shell::Fish),
        _ => None,
    }
}

#[cfg(unix)]
pub(super) fn integrate(cmd: &mut CommandBuilder, scripts: &Path) {
    cmd.env_remove(USER_ZDOTDIR);
    cmd.env_remove(BASH_LOGIN);
    let (Some(shell), Some(scripts_str)) = (integrated_shell(cmd), scripts.to_str()) else {
        return;
    };
    match shell {
        Shell::Zsh => {
            if let Some(prev) = cmd
                .get_env("ZDOTDIR")
                .filter(|v| !v.is_empty())
                .map(OsStr::to_owned)
            {
                cmd.env(USER_ZDOTDIR, prev);
            }
            cmd.env("ZDOTDIR", scripts.join("zsh"));
        }
        Shell::Bash { login } => {
            let program = if cmd.is_default_prog() {
                OsString::from(cmd.get_shell())
            } else {
                cmd.get_argv()[0].clone()
            };
            if login {
                cmd.env(BASH_LOGIN, "1");
            }
            *cmd.get_argv_mut() = vec![
                program,
                OsString::from("--rcfile"),
                scripts.join("bash").join("detached.bash").into_os_string(),
            ];
        }
        Shell::Fish => {
            let mut value = OsString::from(scripts_str);
            value.push(":");
            match cmd.get_env("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
                Some(prev) => value.push(prev),
                None => value.push(XDG_DATA_DEFAULT),
            }
            cmd.env("XDG_DATA_DIRS", value);
        }
    }
}

#[cfg(unix)]
pub(super) fn stage(scripts: ShellScripts) -> io::Result<PathBuf> {
    let hash = fingerprint(scripts);
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let root = base.join(format!(
        "detached-shell-{}-{hash:016x}",
        detached_core::os::uid()
    ));
    stage_in(&root, scripts)?;
    Ok(root.canonicalize().unwrap_or(root))
}

#[cfg(unix)]
fn stage_in(root: &Path, scripts: ShellScripts) -> io::Result<()> {
    ensure_private_dir(root)?;
    let zsh = root.join("zsh");
    let bash = root.join("bash");
    let fish = root.join("fish");
    let fish_conf = fish.join("vendor_conf.d");
    for dir in [&zsh, &bash, &fish, &fish_conf] {
        ensure_private_dir(dir)?;
    }
    write_script(&zsh.join(".zshenv"), scripts.zsh)?;
    write_script(&bash.join("detached.bash"), scripts.bash)?;
    write_script(&fish_conf.join("detached.fish"), scripts.fish)?;
    Ok(())
}

#[cfg(unix)]
fn fingerprint(scripts: ShellScripts) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for part in [scripts.zsh, scripts.bash, scripts.fish] {
        for &byte in &(part.len() as u64).to_le_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        for &byte in part.as_bytes() {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }
    hash
}

#[cfg(unix)]
fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err),
    }
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != detached_core::os::uid() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Invalid shell integration directory",
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn write_script(path: &Path, body: &str) -> io::Result<()> {
    if fs::read_to_string(path).ok().as_deref() == Some(body) {
        return Ok(());
    }
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("Missing script parent directory"))?;
    let tmp = parent.join(format!(".tmp.{}.{seq}", std::process::id()));
    let write = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        file.write_all(body.as_bytes())?;
        fs::rename(&tmp, path)
    })();
    if write.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    fn cmd(argv: &[&str], env: &[(&str, &str)]) -> CommandBuilder {
        let mut b = CommandBuilder::from_argv(argv.iter().map(OsString::from).collect());
        b.env_clear();
        for (k, v) in env {
            b.env(k, v);
        }
        b
    }

    #[test]
    fn only_interactive_zsh_bash_or_fish_is_integrated() {
        for (shell_path, expected) in [
            ("/bin/zsh", Some(Shell::Zsh)),
            ("/bin/bash", Some(Shell::Bash { login: true })),
            ("/opt/homebrew/bin/fish", Some(Shell::Fish)),
            ("/bin/sh", None),
        ] {
            let mut default = CommandBuilder::new_default_prog();
            default.env("SHELL", shell_path);
            assert_eq!(integrated_shell(&default), expected, "{shell_path}");
        }

        for (args, expected) in [
            (&["/bin/zsh", "-l"][..], Some(Shell::Zsh)),
            (&["/bin/zsh"][..], Some(Shell::Zsh)),
            (&["zsh", "-i"][..], Some(Shell::Zsh)),
            (&["/bin/bash", "-l"][..], Some(Shell::Bash { login: true })),
            (&["/bin/bash", "-il"][..], Some(Shell::Bash { login: true })),
            (&["/bin/bash", "-li"][..], Some(Shell::Bash { login: true })),
            (
                &["/bin/bash", "--login"][..],
                Some(Shell::Bash { login: true }),
            ),
            (&["/bin/bash"][..], Some(Shell::Bash { login: false })),
            (&["/bin/bash", "-i"][..], Some(Shell::Bash { login: false })),
            (
                &["/bin/bash", "--interactive"][..],
                Some(Shell::Bash { login: false }),
            ),
            (&["/opt/homebrew/bin/fish", "-l"][..], Some(Shell::Fish)),
            (&["/bin/sh", "-l"][..], None),
            (&["/bin/zsh", "-f"][..], None),
            (&["/bin/zsh", "-c", "echo"][..], None),
            (&["/bin/bash", "script.sh"][..], None),
            (&["/bin/bash", "-c", "echo"][..], None),
            (&["/usr/local/bin/fish", "-c", "echo"][..], None),
            (&["/usr/bin/nvim"][..], None),
            (&["/bin/zshell"][..], None),
        ] {
            assert_eq!(integrated_shell(&cmd(args, &[])), expected, "{args:?}");
        }
    }

    #[test]
    fn integrate_configures_each_shell_and_strips_stale_vars() {
        let scripts = Path::new("/tmp/detached-shell-test");

        let mut zsh = cmd(&["/bin/zsh", "-l"], &[("ZDOTDIR", "/home/u/.zsh")]);
        integrate(&mut zsh, scripts);
        assert_eq!(zsh.get_argv(), &["/bin/zsh", "-l"].map(OsString::from));
        assert_eq!(
            zsh.get_env("ZDOTDIR"),
            Some(OsStr::new("/tmp/detached-shell-test/zsh"))
        );
        assert_eq!(zsh.get_env(USER_ZDOTDIR), Some(OsStr::new("/home/u/.zsh")));

        let mut bash_login = CommandBuilder::new_default_prog();
        bash_login.env_clear();
        bash_login.env("SHELL", "/bin/bash");
        integrate(&mut bash_login, scripts);
        assert_eq!(
            bash_login.get_argv(),
            &[
                "/bin/bash",
                "--rcfile",
                "/tmp/detached-shell-test/bash/detached.bash"
            ]
            .map(OsString::from)
        );
        assert_eq!(bash_login.get_env(BASH_LOGIN), Some(OsStr::new("1")));

        let mut bash_plain = cmd(&["/bin/bash", "-i"], &[(BASH_LOGIN, "1")]);
        integrate(&mut bash_plain, scripts);
        assert_eq!(bash_plain.get_env(BASH_LOGIN), None);
        assert_eq!(
            bash_plain.get_argv(),
            &[
                "/bin/bash",
                "--rcfile",
                "/tmp/detached-shell-test/bash/detached.bash"
            ]
            .map(OsString::from)
        );

        let mut fish = cmd(&["/usr/bin/fish", "-l"], &[]);
        integrate(&mut fish, scripts);
        assert_eq!(
            fish.get_env("XDG_DATA_DIRS"),
            Some(OsStr::new(
                "/tmp/detached-shell-test:/usr/local/share:/usr/share"
            ))
        );

        let mut fish_existing = cmd(&["fish"], &[("XDG_DATA_DIRS", "/opt/share:/usr/share")]);
        integrate(&mut fish_existing, scripts);
        assert_eq!(
            fish_existing.get_env("XDG_DATA_DIRS"),
            Some(OsStr::new("/tmp/detached-shell-test:/opt/share:/usr/share"))
        );

        let mut non_shell = cmd(
            &["/bin/cat"],
            &[(USER_ZDOTDIR, "/x"), (BASH_LOGIN, "1"), ("HOME", "/h")],
        );
        integrate(&mut non_shell, scripts);
        assert_eq!(non_shell.get_env(USER_ZDOTDIR), None);
        assert_eq!(non_shell.get_env(BASH_LOGIN), None);
        assert_eq!(non_shell.get_env("HOME"), Some(OsStr::new("/h")));

        let bad_dir = PathBuf::from(OsStr::from_bytes(b"/tmp/\xff/scripts"));
        let mut zsh_bad = cmd(&["/bin/zsh", "-l"], &[("HOME", "/h")]);
        integrate(&mut zsh_bad, &bad_dir);
        assert_eq!(zsh_bad.get_env("ZDOTDIR"), None);
    }

    #[test]
    fn stage_writes_private_scripts_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("staged");
        let scripts = ShellScripts {
            zsh: "# zsh\n",
            bash: "# bash\n",
            fish: "# fish\n",
        };
        stage_in(&root, scripts).unwrap();
        stage_in(&root, scripts).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("zsh/.zshenv")).unwrap(),
            "# zsh\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("bash/detached.bash")).unwrap(),
            "# bash\n"
        );
        assert_eq!(
            fs::read_to_string(root.join("fish/vendor_conf.d/detached.fish")).unwrap(),
            "# fish\n"
        );
        assert_eq!(root.symlink_metadata().unwrap().mode() & 0o077, 0);

        let staged = stage(ShellScripts {
            zsh: "# canonical-test-zsh\n",
            bash: "# canonical-test-bash\n",
            fish: "# canonical-test-fish\n",
        })
        .unwrap();
        assert_eq!(staged, staged.canonicalize().unwrap());
        let _ = fs::remove_dir_all(&staged);
    }
}
