//! The only place that spawns git, and its rules:
//! - git runs in its own process group, so a kill reaches remote helpers and LFS filters too;
//! - a call returns once git exits, after at most `DRAIN` more reading: a hook's background job can
//!   hold the pipes open forever, so the readers drain to EOF and it never writes into a closed pipe;
//! - the account token goes to network calls, and to switch, merge and `cat-file --filters` only
//!   when LFS is in play (`remotes::lfs_cred`), since hooks inherit git's environment;
//! - writes request graceful shutdown only and retain the repo lock until the writer exits.

use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use super::story::{shown, tell};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::os::{self, ProcessTree};
use crate::state::Cancel;

const READ_LIMIT: Duration = Duration::from_secs(30);
const WRITE_LIMIT: Duration = Duration::from_secs(300);
const SILENCE: Duration = Duration::from_secs(120);
pub(crate) const DRAIN: Duration = Duration::from_secs(1);
const TICK: Duration = Duration::from_millis(50);
const CHANNEL_CAP: usize = 64;
const MAX_STDERR: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// 30 s limit, `GIT_OPTIONAL_LOCKS=0`, cancellable.
    Read,
    /// `--progress`, cancelled after 120 s of stderr silence or on cancel.
    Network,
    /// Requests graceful shutdown after the deadline or on cancel.
    Write,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cred {
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Default)]
pub struct Opts<'a> {
    pub cred: Option<&'a Cred>,
    pub cancel: Option<&'a Cancel>,
    /// Gets each stderr line.
    pub progress: Option<&'a (dyn Fn(&str) + Sync)>,
    /// Stderr silence that cancels a network call; 120 s when None.
    pub silence: Option<Duration>,
    /// Time before requesting graceful shutdown of a write.
    pub write_limit: Option<Duration>,
    /// Gets each stdout line as it arrives instead of collecting stdout; `false` stops git.
    pub lines: Option<LineFn<'a>>,
    /// A private index in place of the repo's.
    pub index: Option<&'a Path>,
    /// Written to git's stdin, which is closed after it.
    pub input: Option<Vec<u8>>,
    /// Stops git with `Error::OutputLimit` once stdout exceeds this many bytes.
    pub max_stdout: Option<usize>,
}

pub type LineFn<'a> = &'a (dyn Fn(&[u8]) -> bool + Sync);

#[derive(Debug)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Output {
    pub fn ok(self) -> Result<Output> {
        if self.code == 0 {
            Ok(self)
        } else {
            Err(Error::Git {
                code: self.code,
                stderr: self.stderr,
            })
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.stdout).into_owned()
    }
}

enum Chunk {
    /// A reader has started.
    Reads,
    Out(Vec<u8>),
    Err(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StopAction {
    ForceKill,
    GracefulThenForce,
    PoliteWait,
}

fn stop_action(kind: Kind) -> StopAction {
    match kind {
        Kind::Read => StopAction::ForceKill,
        Kind::Network => StopAction::GracefulThenForce,
        Kind::Write => StopAction::PoliteWait,
    }
}

fn write_stop_reason(cancelled: bool, stopped: bool, timed_out: bool) -> Option<&'static str> {
    if cancelled || stopped {
        Some("was cancelled")
    } else if timed_out {
        Some("timed out")
    } else {
        None
    }
}

fn start_write_stop(group: u32, progress: Option<&(dyn Fn(&str) + Sync)>) -> Vec<ProcessTree> {
    if let Some(progress) = progress {
        progress("stopping");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let children = ProcessTree::new(group)
        .map(|root| root.descendants().collect())
        .unwrap_or_default();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let children = Vec::new();
    os::kill(group, true);
    children
}

/// Runs git, and again where it died of a worktree that another git is just making.
pub fn run(env: &Env, repo: &Path, args: &[&str], kind: Kind, opts: Opts) -> Result<Output> {
    let start = Instant::now();
    let early = |e: &str| e.contains("failed to read") && e.contains("/commondir: ");
    let mut done = once(env, repo, args, kind, &opts);
    for _ in 0..10 {
        if !matches!(&done, Ok(o) if o.code != 0 && early(&o.stderr)) {
            break;
        }
        thread::sleep(TICK);
        done = once(env, repo, args, kind, &opts);
    }
    tell(repo, args, kind, start.elapsed(), done)
}

fn command(env: &Env, repo: &Path, args: &[&str], kind: Kind, opts: &Opts) -> Command {
    let mut cmd = Command::new(&env.git);
    // `-C` names the repo; these, inherited from a hook that runs us, would override it.
    for k in [
        "GIT_DIR",
        "GIT_COMMON_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
    ] {
        cmd.env_remove(k);
    }
    cmd.envs(env.vars.iter().map(|(k, v)| (k, v)));
    if let Some(index) = opts.index {
        cmd.env("GIT_INDEX_FILE", index);
    }
    if let Some(c) = opts.cred {
        cmd.args(&c.args).envs(c.env.iter().map(|(k, v)| (k, v)));
    }
    if kind == Kind::Read {
        cmd.args(["-c", "log.showSignature=false", "-c", "color.ui=false"]);
    }
    cmd.arg("-C").arg(repo);
    match args {
        // The person's own diff program and colors are for their terminal.
        ["diff", rest @ ..] => cmd
            .args(["diff", "--no-ext-diff", "--no-textconv", "--no-color"])
            .args(rest),
        [sub @ ("fetch" | "push" | "clone"), rest @ ..] if kind == Kind::Network => {
            cmd.arg(sub).arg("--progress").args(rest)
        }
        _ => cmd.args(args),
    };
    cmd.env("PATH", &env.path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin((opts.input.as_ref()).map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    os::group(&mut cmd);
    if kind == Kind::Read {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    }
    cmd
}

fn once(env: &Env, repo: &Path, args: &[&str], kind: Kind, opts: &Opts) -> Result<Output> {
    let mut child = command(env, repo, args, kind, opts).spawn()?;
    let group = child.id();
    if let (Some(input), Some(mut stdin)) = (opts.input.clone(), child.stdin.take()) {
        thread::spawn(move || _ = std::io::Write::write_all(&mut stdin, &input));
    }
    let (tx, rx) = mpsc::sync_channel(CHANNEL_CAP);
    drain(child.stdout.take().unwrap(), tx.clone(), Chunk::Out);
    drain(child.stderr.take().unwrap(), tx, Chunk::Err);

    let (mut stdout, mut stderr, mut line) = (Vec::new(), VecDeque::new(), Vec::new());
    let mut out_bytes = 0usize;
    let mut stopped = false;
    let mut write_stop = None;
    let mut write_wait_reported = false;
    let mut write_children: Vec<ProcessTree> = Vec::new();
    let start = Instant::now();
    let mut heard = start;
    let silence = opts.silence.unwrap_or(SILENCE);
    let write_limit = opts.write_limit.unwrap_or(WRITE_LIMIT);
    let mut exit: Option<(i32, Instant)> = None;
    // On a loaded machine a reader may start long after git exits.
    let (mut unread, mut reading) = (2, start);
    loop {
        if !write_wait_reported
            && write_stop
                .is_some_and(|(_, sent): (&str, Instant)| sent.elapsed() >= Duration::from_secs(5))
        {
            if let Some(progress) = opts.progress {
                progress(
                    "Git has not stopped. The write outcome is unresolved and the repository remains locked.",
                );
            }
            write_wait_reported = true;
        }
        let draining = exit.is_some() && !write_children.iter().any(|p| p.alive());
        match rx.recv_timeout(TICK) {
            Ok(Chunk::Reads) => (unread, reading) = (unread - 1, Instant::now()),
            Ok(Chunk::Out(b)) => {
                out_bytes = out_bytes.saturating_add(b.len());
                if let Some(limit) = opts.max_stdout
                    && out_bytes > limit
                {
                    os::kill(group, false);
                    drop(rx);
                    let _ = child.wait();
                    return Err(Error::OutputLimit { limit });
                }
                stdout.extend(b);
                if let Some(f) = opts.lines.filter(|_| !stopped) {
                    while let Some(i) = stdout.iter().position(|&c| c == b'\n') {
                        let l: Vec<u8> = stdout.drain(..=i).collect();
                        if !f(&l[..i]) {
                            stopped = true;
                            if stop_action(kind) != StopAction::PoliteWait {
                                os::kill(group, false);
                            }
                            break;
                        }
                    }
                }
            }
            Ok(Chunk::Err(b)) => {
                heard = Instant::now();
                if let Some(p) = opts.progress {
                    for &c in &b {
                        if c != b'\r' && c != b'\n' {
                            line.push(c);
                        } else if !line.is_empty() {
                            p(&String::from_utf8_lossy(&line));
                            line.clear();
                        }
                    }
                }
                stderr.extend(b);
                stderr.drain(..stderr.len().saturating_sub(MAX_STDERR));
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) if draining => break,
            // Both pipes closed: reap immediately before polling.
            Err(RecvTimeoutError::Disconnected) => {
                if exit.is_none() {
                    if let Some(s) = child.try_wait()? {
                        exit = Some((s.code().unwrap_or(-1), Instant::now()));
                        if !write_children.iter().any(|p| p.alive()) {
                            break;
                        }
                        continue;
                    }
                    thread::sleep(Duration::from_millis(1));
                } else {
                    thread::sleep(TICK);
                }
            }
        }
        // A hook's background job can hold the pipes open long after git exits.
        if let Some((_, at)) = exit {
            if draining && unread == 0 && at.max(reading).elapsed() >= DRAIN {
                break;
            }
            continue;
        }
        if let Some(s) = child.try_wait()? {
            exit = Some((s.code().unwrap_or(-1), Instant::now()));
            continue;
        }
        let cancelled = opts.cancel.is_some_and(|c| c.load(Ordering::SeqCst));
        if stop_action(kind) == StopAction::PoliteWait {
            if write_stop.is_none()
                && let Some(reason) =
                    write_stop_reason(cancelled, stopped, start.elapsed() >= write_limit)
            {
                write_stop = Some((reason, Instant::now()));
                write_children = start_write_stop(group, opts.progress);
            }
            continue;
        }
        let error = match kind {
            _ if cancelled => Error::Cancelled,
            Kind::Read if start.elapsed() > READ_LIMIT => {
                Error::Other(format!("git {} timed out after 30 s", shown(args)))
            }
            Kind::Network if heard.elapsed() > silence => {
                let (git, secs) = (shown(args), silence.as_secs());
                Error::Other(format!("git {git} stopped: no response for {secs} s"))
            }
            _ => continue,
        };
        drop(rx);
        if stop_action(kind) == StopAction::GracefulThenForce {
            stop(group, &mut child);
        } else {
            os::kill(group, false);
            let _ = child.wait();
        }
        return Err(error);
    }
    if let Some((reason, _)) = write_stop {
        return Err(Error::Other(format!(
            "The Git write {reason}. The outcome is uncertain. Check the repository before retrying."
        )));
    }
    if stopped {
        return Ok(Output {
            code: 0,
            stdout: vec![],
            stderr: String::new(),
        });
    }
    if let (Some(f), false) = (opts.lines, stdout.is_empty()) {
        f(&std::mem::take(&mut stdout));
    }
    Ok(Output {
        code: exit.map_or(-1, |(c, _)| c),
        stdout,
        stderr: super::without_counters(&String::from_utf8_lossy(stderr.make_contiguous())),
    })
}

/// Reads until EOF, after `run` returned too, so a lingering writer never gets EPIPE.
fn drain(mut r: impl Read + Send + 'static, tx: SyncSender<Chunk>, wrap: fn(Vec<u8>) -> Chunk) {
    thread::spawn(move || {
        let mut buf = [0; 8192];
        let mut open = tx.send(Chunk::Reads).is_ok();
        while let Ok(n @ 1..) = r.read(&mut buf) {
            if open && tx.send(wrap(buf[..n].to_vec())).is_err() {
                open = false;
            }
        }
    });
}

/// SIGTERM lets git remove its lock files; SIGKILL then takes whatever is left in the group.
fn stop(group: u32, child: &mut Child) {
    os::kill(group, true);
    let until = Instant::now() + Duration::from_secs(5);
    while child.try_wait().ok().flatten().is_none() && Instant::now() < until {
        thread::sleep(TICK);
    }
    os::kill(group, false);
    let _ = child.wait();
}

/// stdout of a plain call; a non-zero exit is an error.
pub fn out(env: &Env, repo: &Path, args: &[&str], kind: Kind) -> Result<String> {
    Ok(run(env, repo, args, kind, Opts::default())?.ok()?.text())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use std::path::PathBuf;
    use std::sync::Mutex;

    /// A clone with remote `slow` whose ssh never answers; the ssh stand-in records its group.
    #[cfg(unix)]
    fn silent_remote(sb: &Sandbox) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let work = sb.clone_pair("work");
        let pgid = sb.path("pgid");
        let ssh = sb.path("silent-ssh");
        let script = format!(
            // Renamed into place: the test acts as soon as the file exists.
            "#!/bin/sh\nps -o pgid= -p $$ > '{0}.tmp' && mv '{0}.tmp' '{0}'\nexec sleep 60\n",
            pgid.display()
        );
        std::fs::write(&ssh, script).unwrap();
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).unwrap();
        sb.git(
            &work,
            &["config", "core.sshCommand", &format!("'{}'", ssh.display())],
        );
        sb.git(&work, &["config", "ssh.variant", "simple"]);
        sb.git(
            &work,
            &["remote", "add", "slow", "ssh://example.invalid/x.git"],
        );
        (work, pgid)
    }

    #[cfg(unix)]
    fn group_gone(pgid: &Path) -> bool {
        let pg: i32 = std::fs::read_to_string(pgid)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if unsafe { libc::killpg(pg, 0) } != 0 {
                return true;
            }
            thread::sleep(TICK);
        }
        false
    }

    fn lock_files(dir: &Path) -> Vec<PathBuf> {
        let mut found = vec![];
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.file_type().unwrap().is_dir() {
                found.extend(lock_files(&e.path()));
            } else if e.path().extension().is_some_and(|x| x == "lock") {
                found.push(e.path());
            }
        }
        found
    }

    #[test]
    #[cfg(unix)]
    fn cancel_stops_the_whole_group_and_leaves_no_lock() {
        let sb = Sandbox::new();
        let (work, pgid) = silent_remote(&sb);
        let cancel = Cancel::default();
        let (c, p) = (cancel.clone(), pgid.clone());
        thread::spawn(move || {
            while !p.exists() {
                thread::sleep(Duration::from_millis(10));
            }
            c.store(true, Ordering::SeqCst);
        });
        let opts = Opts {
            cancel: Some(&cancel),
            ..Default::default()
        };
        let r = run(
            &sb.state.env(),
            &work,
            &["fetch", "slow"],
            Kind::Network,
            opts,
        );
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        assert!(group_gone(&pgid));
        assert_eq!(lock_files(&work.join(".git")), Vec::<PathBuf>::new());
    }

    #[test]
    #[cfg(unix)]
    fn silent_server_is_stopped_after_the_silence_limit() {
        let sb = Sandbox::new();
        let (work, pgid) = silent_remote(&sb);
        let start = Instant::now();
        let opts = Opts {
            silence: Some(Duration::from_secs(2)),
            ..Default::default()
        };
        let r = run(
            &sb.state.env(),
            &work,
            &["fetch", "slow"],
            Kind::Network,
            opts,
        );
        assert!(
            matches!(&r, Err(Error::Other(e)) if e.contains("no response")),
            "{r:?}"
        );
        assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(8)));
        assert!(group_gone(&pgid));
    }

    #[cfg(windows)]
    fn silent_remote_win(sb: &Sandbox) -> (PathBuf, PathBuf) {
        let work = sb.clone_pair("work");
        let pid = sb.path("ssh.pid");
        let script = sb.path("silent-ssh.ps1");
        std::fs::write(
            &script,
            format!(
                "$PID | Set-Content -LiteralPath '{0}.tmp'\r\n\
                 Move-Item -LiteralPath '{0}.tmp' -Destination '{0}'\r\n\
                 Start-Sleep -Seconds 60\r\n",
                pid.display()
            ),
        )
        .unwrap();
        let cmd = format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -File '{}'",
            crate::testutil::sh_path(&script)
        );
        sb.git(&work, &["config", "core.sshCommand", &cmd]);
        sb.git(&work, &["config", "ssh.variant", "simple"]);
        sb.git(
            &work,
            &["remote", "add", "slow", "ssh://example.invalid/x.git"],
        );
        (work, pid)
    }

    #[cfg(windows)]
    #[test]
    fn cancel_stops_the_fetch_tree_and_leaves_no_lock() {
        let sb = Sandbox::new();
        let (work, pid_file) = silent_remote_win(&sb);
        let cancel = Cancel::default();
        let (c, p) = (cancel.clone(), pid_file.clone());
        let trigger = thread::spawn(move || {
            crate::testutil::eventually("pid file written", || p.exists());
            c.store(true, Ordering::SeqCst);
        });
        let opts = Opts {
            cancel: Some(&cancel),
            ..Default::default()
        };
        let r = run(
            &sb.state.env(),
            &work,
            &["fetch", "slow"],
            Kind::Network,
            opts,
        );
        trigger.join().unwrap();
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        crate::testutil::eventually("ssh process stopped", || !crate::testutil::alive(pid));
        assert_eq!(lock_files(&work.join(".git")), Vec::<PathBuf>::new());
    }

    #[cfg(windows)]
    #[test]
    fn silent_server_is_stopped_after_the_silence_limit_on_windows() {
        let sb = Sandbox::new();
        let (work, pid_file) = silent_remote_win(&sb);
        let start = Instant::now();
        let opts = Opts {
            silence: Some(crate::testutil::scaled(Duration::from_secs(2))),
            ..Default::default()
        };
        let r = run(
            &sb.state.env(),
            &work,
            &["fetch", "slow"],
            Kind::Network,
            opts,
        );
        assert!(
            matches!(&r, Err(Error::Other(e)) if e.contains("no response")),
            "{r:?}"
        );
        assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(10)));
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        crate::testutil::eventually("ssh process stopped", || !crate::testutil::alive(pid));
    }

    #[test]
    #[cfg(unix)]
    fn a_stalled_write_is_terminated_gracefully_and_reports_uncertainty() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let env = sb.state.env();
        let before = out(&env, &work, &["rev-parse", "HEAD"], Kind::Read).unwrap();
        std::fs::write(work.join("edit"), "edited").unwrap();
        sb.git(&work, &["add", "edit"]);
        sb.hook(
            &work,
            "pre-commit",
            "trap 'echo stopped > hook-stopped; exit 1' TERM\necho ready >&2\nwhile :; do sleep 30; done",
        );
        let lines = Mutex::new(Vec::<String>::new());
        let progress = |l: &str| lines.lock().unwrap().push(l.to_string());
        let start = Instant::now();
        let opts = Opts {
            progress: Some(&progress),
            write_limit: Some(crate::testutil::scaled(Duration::from_secs(2))),
            ..Default::default()
        };
        let result = run(
            &env,
            &work,
            &[
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "-m",
                "test",
            ],
            Kind::Write,
            opts,
        );
        assert!(
            matches!(&result, Err(Error::Other(e)) if e.contains("timed out") && e.contains("outcome is uncertain")),
            "{result:?}"
        );
        assert!(start.elapsed() < crate::testutil::scaled(Duration::from_secs(10)));
        assert!(lines.into_inner().unwrap().iter().any(|l| l == "stopping"));
        assert!(work.join("hook-stopped").is_file());
        assert_eq!(
            out(&env, &work, &["rev-parse", "HEAD"], Kind::Read).unwrap(),
            before
        );
        assert!(lock_files(&work.join(".git")).is_empty());
    }

    #[test]
    fn write_stop_decision_is_polite_only_and_never_force_kills() {
        assert_eq!(stop_action(Kind::Write), StopAction::PoliteWait);
        assert_eq!(stop_action(Kind::Network), StopAction::GracefulThenForce);
        assert_eq!(stop_action(Kind::Read), StopAction::ForceKill);
        assert_eq!(write_stop_reason(false, false, false), None);
        assert_eq!(write_stop_reason(true, false, false), Some("was cancelled"));
        assert_eq!(write_stop_reason(false, true, false), Some("was cancelled"));
        assert_eq!(write_stop_reason(false, false, true), Some("timed out"));
        assert_eq!(write_stop_reason(true, false, true), Some("was cancelled"));
    }

    #[test]
    #[cfg(unix)]
    fn a_cancelled_write_reports_stopping_and_releases_the_repo_lock_on_exit() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let env = sb.state.env();
        std::fs::write(work.join("edit"), "edited").unwrap();
        sb.git(&work, &["add", "edit"]);
        sb.hook(
            &work,
            "pre-commit",
            "trap 'echo stopped > hook-stopped; exit 1' TERM\necho ready >&2\nwhile :; do sleep 30; done",
        );
        let cancel = Cancel::default();
        let lines = Mutex::new(Vec::<String>::new());
        let progress = |l: &str| {
            lines.lock().unwrap().push(l.to_string());
            if l == "ready" {
                cancel.store(true, Ordering::SeqCst);
            } else if l == "stopping" {
                assert!(sb.state.locks.get(&work).try_lock().is_err());
            }
        };
        let opts = Opts {
            cancel: Some(&cancel),
            progress: Some(&progress),
            ..Default::default()
        };
        let result = crate::git::locked(&sb.state, &work, || {
            run(
                &env,
                &work,
                &[
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.com",
                    "commit",
                    "-m",
                    "test",
                ],
                Kind::Write,
                opts,
            )
        });
        assert!(
            matches!(&result, Err(Error::Other(e)) if e.contains("was cancelled") && e.contains("outcome is uncertain")),
            "{result:?}"
        );
        assert!(lines.into_inner().unwrap().iter().any(|l| l == "stopping"));
        assert!(work.join("hook-stopped").is_file());
        assert!(sb.state.locks.get(&work).try_lock().is_ok());
        assert!(lock_files(&work.join(".git")).is_empty());
    }

    #[test]
    fn network_calls_stream_progress_lines() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let other = sb.clone_pair("other");
        sb.commit(&other, "g", "1\n", "remote");
        sb.git(&other, &["push", "-q"]);
        let lines = Mutex::new(Vec::<String>::new());
        let progress = |l: &str| lines.lock().unwrap().push(l.to_string());
        let opts = Opts {
            progress: Some(&progress),
            ..Default::default()
        };
        let args = ["fetch", "origin"];
        run(&sb.state.env(), &work, &args, Kind::Network, opts)
            .unwrap()
            .ok()
            .unwrap();
        let lines = lines.into_inner().unwrap();
        assert!(lines.iter().any(|l| l.contains("objects")), "{lines:?}");
    }

    #[test]
    fn a_worktree_that_another_git_is_just_making_is_waited_for() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.git(&work, &["worktree", "add", "-q", "../tree"]);
        let made = work.join(".git/worktrees/tree/commondir");
        let whole = std::fs::read(&made).unwrap();
        std::fs::write(&made, "").unwrap();
        // The other git writes it once this one has died of it.
        let write = |_: &str| std::fs::write(&made, &whole).unwrap();
        let opts = Opts {
            progress: Some(&write),
            ..Opts::default()
        };
        let env = sb.state.env();
        let done = run(&env, &work, &["worktree", "list"], Kind::Read, opts).unwrap();
        assert!(done.text().contains("[tree]"), "{}", done.stderr);
    }

    #[test]
    fn max_stdout_stops_git_without_reading_a_big_blob() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let env = sb.state.env();
        std::fs::write(work.join("big"), vec![b'a'; 2 * 1024 * 1024]).unwrap();
        sb.git(&work, &["add", "big"]);
        sb.git(&work, &["commit", "-qm", "big"]);

        let err = run(
            &env,
            &work,
            &["cat-file", "blob", "HEAD:big"],
            Kind::Read,
            Opts {
                max_stdout: Some(16 * 1024),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(
            matches!(err, Error::OutputLimit { limit: 16384 }),
            "{err:?}"
        );

        let exact = run(
            &env,
            &work,
            &["cat-file", "blob", "HEAD:f"],
            Kind::Read,
            Opts {
                max_stdout: Some(8),
                ..Default::default()
            },
        )
        .unwrap()
        .ok()
        .unwrap();
        assert_eq!(exact.stdout, b"initial\n");

        let over = run(
            &env,
            &work,
            &["cat-file", "blob", "HEAD:f"],
            Kind::Read,
            Opts {
                max_stdout: Some(7),
                ..Default::default()
            },
        )
        .unwrap_err();
        assert!(matches!(over, Error::OutputLimit { limit: 7 }), "{over:?}");
    }
}
