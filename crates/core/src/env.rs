use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::git::runner::Kind;
use crate::types::EnvInfo;

/// PATH, git binary and extra variables every git process gets, and the login shell's whole
/// environment, which a defined process gets.
#[derive(Debug, Clone, Default)]
pub struct Env {
    pub path: String,
    pub git: PathBuf,
    pub vars: Vec<(String, String)>,
    /// Empty on Windows, where the app has the user's environment as is.
    pub login: Arc<Vec<(String, String)>>,
    /// Attached display session's variables, overriding the process's own.
    pub display: Option<crate::owner::DisplayEnv>,
}

impl Env {
    /// Immediate process environment, without spawning a login shell or `xcrun`.
    pub fn from_process(git_override: Option<&str>) -> Env {
        let path = if cfg!(windows) {
            std::env::var("PATH").unwrap_or_default()
        } else {
            fallback_path()
        };
        let git = chosen(git_override)
            .or_else(|| which("git", &path))
            .unwrap_or_else(|| PathBuf::from(if cfg!(unix) { "/usr/bin/git" } else { "git" }));
        Env {
            path,
            git,
            vars: vec![],
            login: Arc::new(Vec::new()),
            display: None,
        }
    }

    /// Also says whether PATH came from the login shell rather than the fallback.
    pub fn detect(git_override: Option<&str>) -> (Env, bool) {
        #[cfg(unix)]
        let shell = std::env::var("SHELL").ok().filter(|s| !s.is_empty());
        #[cfg(unix)]
        let login =
            unix::login_env(&shell.unwrap_or_else(crate::os::login_shell), &[]).unwrap_or_default();
        #[cfg(unix)]
        let probed = login
            .iter()
            .find(|(k, _)| k == "PATH")
            .map(|(_, v)| v.clone());
        // A Windows app gets the user's environment as is.
        #[cfg(windows)]
        let (login, probed) = (Vec::new(), std::env::var("PATH").ok());
        let from_shell = probed.is_some();
        let path = probed.unwrap_or_else(fallback_path);
        let git = chosen(git_override)
            .or_else(|| find_git(&path))
            .unwrap_or_else(|| PathBuf::from(if cfg!(unix) { "/usr/bin/git" } else { "git" }));
        (
            Env {
                path,
                git,
                vars: vec![],
                login: Arc::new(login),
                display: None,
            },
            from_shell,
        )
    }

    pub fn info(&self) -> EnvInfo {
        let version = crate::git::runner::out(self, Path::new("/"), &["--version"], Kind::Read)
            .map(|v| v.trim().to_string())
            .unwrap_or_default();
        EnvInfo {
            git_path: self.git.display().to_string(),
            git_version: version,
            path: self.path.clone(),
        }
    }
}

fn chosen(git: Option<&str>) -> Option<PathBuf> {
    git.filter(|git| !git.trim().is_empty()).map(PathBuf::from)
}

fn fallback_path() -> String {
    let base = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin:/usr/sbin:/sbin".into());
    format!("/opt/homebrew/bin:/usr/local/bin:{base}")
}

/// macOS's /usr/bin/git is an xcrun shim that costs a process (and a license check) per call.
pub fn find_git(path: &str) -> Option<PathBuf> {
    let git = which("git", path)?;
    #[cfg(target_os = "macos")]
    if git == Path::new("/usr/bin/git") {
        let out = std::process::Command::new("xcrun")
            .args(["--find", "git"])
            .output()
            .ok()?;
        let real = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if out.status.success() && real.is_file() {
            return Some(real);
        }
    }
    Some(git)
}

#[cfg(any(windows, test))]
const WINDOWS_PATHEXT: &[&str] = &[".exe", ".cmd", ".bat", ".com"];

#[cfg(any(windows, test))]
fn windows_exts(pathext: Option<&str>) -> Vec<String> {
    let mut rest = Vec::new();
    if let Some(raw) = pathext {
        for ext in raw.split(';') {
            let ext = ext.trim().to_ascii_lowercase();
            let ext = if ext.starts_with('.') {
                ext
            } else {
                format!(".{ext}")
            };
            if WINDOWS_PATHEXT.contains(&ext.as_str()) && ext != ".exe" && !rest.contains(&ext) {
                rest.push(ext);
            }
        }
    }
    if rest.is_empty() && pathext.is_none_or(|s| s.trim().is_empty()) {
        rest.extend([".cmd", ".bat", ".com"].map(String::from));
    }
    let mut all = vec![".exe".to_string()];
    all.extend(rest);
    all
}

#[cfg(any(windows, test))]
fn which_windows(
    bin: &str,
    dirs: &[PathBuf],
    pathext: Option<&str>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let exts = windows_exts(pathext);
    let lower = bin.to_ascii_lowercase();
    if exts.iter().any(|ext| lower.ends_with(ext)) {
        return dirs.iter().map(|d| d.join(bin)).find(|p| is_file(p));
    }
    // Try .exe across all PATH dirs first so a native binary beats a batch shim.
    let exe = format!("{bin}.exe");
    if let Some(found) = dirs.iter().map(|d| d.join(&exe)).find(|p| is_file(p)) {
        return Some(found);
    }
    for dir in dirs {
        for ext in &exts[1..] {
            let candidate = dir.join(format!("{bin}{ext}"));
            if is_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn which(bin: &str, path: &str) -> Option<PathBuf> {
    // A relative entry would find a binary in whatever folder the app runs from.
    #[cfg(windows)]
    {
        let dirs: Vec<_> = std::env::split_paths(path)
            .filter(|d| d.is_absolute())
            .collect();
        let pathext = std::env::var("PATHEXT").ok();
        which_windows(bin, &dirs, pathext.as_deref(), crate::os::is_executable)
    }
    #[cfg(not(windows))]
    {
        std::env::split_paths(path)
            .filter(|d| d.is_absolute())
            .map(|d| d.join(bin))
            .find(|p| crate::os::is_executable(p))
    }
}

#[cfg(unix)]
mod unix {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::{Duration, Instant};

    pub(super) const MARK: &str = "__WB__";

    /// What the shell keeps for itself.
    const OWN: &[&str] = &["PWD", "OLDPWD", "SHLVL", "_"];

    /// The interactive login shell's environment, so `.zshrc` additions (nvm, fnm) count; rc
    /// files may print, hence markers. Stops at the closing marker: a job the rc files disowned
    /// can hold the pipe open forever.
    pub(super) fn login_env(shell: &str, envs: &[(&str, &str)]) -> Option<Vec<(String, String)>> {
        let all = login(shell, envs)?;
        let vars = all.split('\0').filter_map(|e| e.split_once('='));
        let vars = vars.filter(|(k, _)| !k.is_empty() && !OWN.contains(k));
        let vars: Vec<_> = vars.map(|(k, v)| (k.to_string(), v.to_string())).collect();
        vars.iter().any(|(k, _)| k == "PATH").then_some(vars)
    }

    fn login(shell: &str, envs: &[(&str, &str)]) -> Option<String> {
        let mut cmd = Command::new(shell);
        cmd.args([
            "-l",
            "-i",
            "-c",
            &format!("printf '{MARK}'; env -0; printf '{MARK}'"),
        ])
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        // A new session, not just a group: `zsh -i` in a background group of the app's tty stops on SIGTTOU.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            })
        };
        let mut child = cmd.spawn().ok()?;
        let mut stdout = child.stdout.take()?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = stdout.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut out = Vec::new();
        let all = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(b) => {
                    out.extend(b);
                    if let Some(p) = parse_marked(&String::from_utf8_lossy(&out)) {
                        break Some(p);
                    }
                }
                Err(RecvTimeoutError::Disconnected) => break None,
                Err(RecvTimeoutError::Timeout) => {
                    unsafe { libc::killpg(child.id() as i32, libc::SIGKILL) };
                    break None;
                }
            }
        };
        std::thread::spawn(move || child.wait());
        all
    }

    pub(super) fn parse_marked(out: &str) -> Option<String> {
        let start = out.find(MARK)? + MARK.len();
        let len = out[start..].find(MARK)?;
        let path = &out[start..start + len];
        (!path.is_empty()).then(|| path.to_string())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::unix::*;
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn parses_path_between_markers_despite_rc_noise() {
        let out = format!("Welcome!\n{MARK}/a:/b{MARK}\nbye");
        assert_eq!(parse_marked(&out).as_deref(), Some("/a:/b"));
        assert_eq!(parse_marked("no markers"), None);
    }

    #[test]
    fn an_empty_git_path_and_a_missing_shell_fall_to_the_systems_own() {
        const CHILD: &str = "DETACHED_TEST_NO_SHELL";
        if std::env::var_os(CHILD).is_none() {
            return crate::testutil::again(|cmd| _ = cmd.env(CHILD, "1").env_remove("SHELL"));
        }
        assert!(Env::from_process(Some(" ")).git.is_absolute());
        let (env, from_shell) = Env::detect(Some(""));
        assert!(env.git.is_absolute());
        assert!(from_shell);
    }

    #[test]
    fn a_program_is_a_file_that_can_run() {
        let dir = tempfile::tempdir().unwrap();
        let [note, tool] = ["a", "b"].map(|d| dir.path().join(d));
        for dir in [&note, &tool] {
            std::fs::create_dir(dir).unwrap();
        }
        std::fs::write(note.join("tool"), "").unwrap();
        crate::testutil::program(&tool.join("tool"));
        let path = std::env::join_paths([&note, &tool]).unwrap();
        assert_eq!(
            which("tool", path.to_str().unwrap()),
            Some(tool.join("tool"))
        );
    }

    fn zsh() -> bool {
        let there = std::path::Path::new("/bin/zsh").exists();
        assert!(there || std::env::var_os("CI").is_none(), "no zsh in CI");
        there
    }

    #[test]
    fn reads_zshrc_additions_and_the_whole_environment() {
        if !zsh() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let rc = "echo hello from rc\nexport PATH=\"/wb-test-bin:$PATH\"\n\
            export JAVA_HOME_TEST='/opt/java 21'\nexport MULTI='a\nb'\n";
        std::fs::write(dir.path().join(".zshrc"), rc).unwrap();
        let zdotdir = dir.path().to_str().unwrap();
        let vars = login_env("/bin/zsh", &[("ZDOTDIR", zdotdir)]).unwrap();
        let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let path = get("PATH").unwrap();
        assert!(path.split(':').any(|p| p == "/wb-test-bin"), "{path}");
        assert_eq!(get("JAVA_HOME_TEST"), Some("/opt/java 21"));
        assert_eq!(get("MULTI"), Some("a\nb"));
        assert_eq!(get("SHLVL"), None);
    }

    #[test]
    fn a_disowned_rc_job_holding_stdout_does_not_block() {
        if !zsh() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        // The job ends with the folder of the test.
        let rc = "for i in {1..300}; do [ -d $ZDOTDIR ] || break; sleep 0.1; done &!\n";
        std::fs::write(dir.path().join(".zshrc"), rc).unwrap();
        let start = Instant::now();
        let zdotdir = dir.path().to_str().unwrap();
        assert!(login_env("/bin/zsh", &[("ZDOTDIR", zdotdir)]).is_some());
        assert!(
            start.elapsed() < crate::testutil::scaled(Duration::from_secs(4)),
            "{:?}",
            start.elapsed()
        );
    }
}

#[cfg(test)]
mod which_tests {
    use super::*;

    #[test]
    fn windows_which_prefers_exe_across_path_then_pathext_shims() {
        let dir = tempfile::tempdir().unwrap();
        let [npm, bin] = ["npm", "bin"].map(|d| dir.path().join(d));
        for d in [&npm, &bin] {
            std::fs::create_dir(d).unwrap();
        }
        let dirs = vec![npm.clone(), bin.clone()];
        let is_file = |p: &Path| p.is_file();

        std::fs::write(npm.join("claude.cmd"), "").unwrap();
        assert_eq!(
            which_windows("claude", &dirs, None, is_file),
            Some(npm.join("claude.cmd"))
        );

        // An .exe anywhere on PATH wins over an earlier .cmd shim.
        std::fs::write(bin.join("claude.exe"), "").unwrap();
        assert_eq!(
            which_windows(
                "claude",
                &dirs,
                Some(".COM;.EXE;.BAT;.CMD;.VBS;.JS"),
                is_file
            ),
            Some(bin.join("claude.exe"))
        );

        // Non-runnable PATHEXT entries are ignored and custom order is honoured.
        std::fs::write(npm.join("tool.js"), "").unwrap();
        assert_eq!(
            which_windows("tool", &dirs, Some(".JS;.VBS;.BAT;.CMD"), is_file),
            None
        );
        std::fs::write(npm.join("tool.cmd"), "").unwrap();
        std::fs::write(npm.join("tool.bat"), "").unwrap();
        assert_eq!(
            which_windows("tool", &dirs, Some(".BAT;.CMD"), is_file),
            Some(npm.join("tool.bat"))
        );
        assert_eq!(
            which_windows("tool", &dirs, None, is_file),
            Some(npm.join("tool.cmd"))
        );

        // Explicit PATHEXT extensions match directly; version dots still append PATHEXT.
        assert_eq!(
            which_windows("claude.cmd", &dirs, None, is_file),
            Some(npm.join("claude.cmd"))
        );
        std::fs::write(npm.join("python3.11.cmd"), "").unwrap();
        assert_eq!(
            which_windows("python3.11", &dirs, None, is_file),
            Some(npm.join("python3.11.cmd"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_which_finds_cmd_and_prefers_exe_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let [npm, bin] = ["npm", "bin"].map(|d| dir.path().join(d));
        for d in [&npm, &bin] {
            std::fs::create_dir(d).unwrap();
        }
        std::fs::write(npm.join("tool.cmd"), "@echo hi\r\n").unwrap();
        let path = std::env::join_paths([&npm, &bin]).unwrap();
        let path = path.to_str().unwrap();
        assert_eq!(which("tool", path), Some(npm.join("tool.cmd")));

        std::fs::write(bin.join("tool.exe"), "").unwrap();
        assert_eq!(which("tool", path), Some(bin.join("tool.exe")));
    }
}
