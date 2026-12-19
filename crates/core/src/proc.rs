pub mod pty;

pub(crate) mod agent_temp;
pub use agent_temp::AgentTemp;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod leash;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use leash::run_agent_leash;

use std::ffi::OsString;
use std::io::{self, BufRead, Read};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::env::Env;
use crate::error::{Error, Result};
use crate::os::ProcessTree;

/// What every agent process gets when set: what a shell, a CLI and their toolchains need.
pub const ALLOWED: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "TMP",
    "TEMP",
    "SSH_AUTH_SOCK",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "USERPROFILE",
    "USERNAME",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "PATHEXT",
];

/// How long an adapter gets to exit once its stdin closes, before a kill.
pub const GRACE: Duration = Duration::from_secs(5);
/// Maximum single stdout line accepted from an agent process.
pub const MAX_LINE: usize = 32 * 1024 * 1024;
const TAIL: usize = 4000;

/// Reads one newline-delimited line into `buf`, decoding invalid UTF-8 lossily and stripping
/// trailing `\r\n` or `\n`. Returns `Ok(None)` at EOF, or `InvalidData` above `MAX_LINE` bytes.
pub fn read_line(reader: &mut impl BufRead, buf: &mut Vec<u8>) -> io::Result<Option<String>> {
    buf.clear();
    let n = reader.take(MAX_LINE as u64 + 1).read_until(b'\n', buf)?;
    if n == 0 {
        return Ok(None);
    }
    if n > MAX_LINE {
        buf.clear();
        buf.shrink_to(0);
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Agent output line exceeded 32 MiB.",
        ));
    }
    if buf.ends_with(b"\n") {
        buf.pop();
        if buf.ends_with(b"\r") {
            buf.pop();
        }
    }
    let line = String::from_utf8_lossy(buf).into_owned();
    if buf.capacity() > 64 * 1024 {
        buf.clear();
        buf.shrink_to(64 * 1024);
    }
    Ok(Some(line))
}

/// `ALLOWED` and `extra`, each only when `get` has it.
pub fn env(extra: &[&str], get: impl Fn(&str) -> Option<OsString>) -> Vec<(String, OsString)> {
    let names = ALLOWED.iter().chain(extra);
    names
        .filter_map(|k| Some((k.to_string(), get(k)?)))
        .collect()
}

/// The app's env as an agent's parent: PATH from the login shell, core's variables over the
/// process's own.
pub fn parent(env: &Env) -> impl Fn(&str) -> Option<OsString> + '_ {
    move |k| match k {
        "PATH" => Some(env.path.clone().into()),
        _ => {
            if let Some(display) = &env.display
                && let Some((_, v)) = display.vars().into_iter().find(|(n, _)| *n == k)
            {
                return v.map(Into::into);
            }
            (env.vars.iter().find(|(n, _)| n == k))
                .map(|(_, v)| v.into())
                .or_else(|| std::env::var_os(k))
        }
    }
}

pub(crate) fn toolchains(
    core: &crate::state::AppState,
    vars: &mut Vec<(String, OsString)>,
    shared_cache: bool,
) {
    let env = core.env();
    let get = parent(&env);
    for key in [
        "GRADLE_USER_HOME",
        "GRADLE_RO_DEP_CACHE",
        "ANDROID_HOME",
        "JAVA_HOME",
    ] {
        let configured = get(key).filter(|value| !value.is_empty()).or_else(|| {
            env.login
                .iter()
                .find_map(|(name, value)| (name == key && !value.is_empty()).then(|| value.into()))
        });
        if let Some(value) = configured {
            vars.retain(|(name, _)| name != key);
            vars.push((key.into(), value));
        }
    }
    let existing = get("HOME")
        .or_else(|| get("USERPROFILE"))
        .map(|home| PathBuf::from(home).join(".gradle"));
    if shared_cache
        && !vars.iter().any(|(name, _)| name == "GRADLE_USER_HOME")
        && existing.is_none_or(|dir| {
            dir.symlink_metadata()
                .is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
        })
    {
        vars.push((
            "GRADLE_USER_HOME".into(),
            core.cache_dir.join("gradle").into(),
        ));
    }
}

/// The Auto cache is writable only within a single exact set of trusted repositories.
pub(crate) fn scoped_gradle(
    core: &crate::state::AppState,
    checkouts: &[&str],
) -> Result<Option<PathBuf>> {
    use sha2::{Digest, Sha256};

    let env = core.env();
    let mut roots = std::collections::BTreeSet::new();
    for path in checkouts {
        let Ok(common) = crate::git::git_common_dir(&env, std::path::Path::new(path)) else {
            return Ok(None);
        };
        roots.insert(std::fs::canonicalize(&common)?);
    }
    if roots.is_empty() {
        return Ok(None);
    }
    let mut hash = Sha256::new();
    for root in roots {
        hash.update(root.as_os_str().as_encoded_bytes());
        hash.update([0]);
    }
    let root = crate::store::real_root(&core.cache_dir)?;
    std::fs::create_dir_all(&root)?;
    let mut scope = root;
    #[cfg_attr(windows, allow(unused_mut))]
    let mut dirs = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dirs.mode(0o700);
    }
    for name in ["gradle-auto".to_owned(), hex::encode(hash.finalize())] {
        scope.push(name);
        match dirs.create(&scope) {
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists
                    && scope.symlink_metadata()?.is_dir() => {}
            other => other?,
        }
    }
    Ok(Some(scope))
}

/// Runs a process-group probe with a deadline for its output and exit.
pub(crate) fn probe_output(cmd: &mut Command, timeout: Duration) -> Result<Output> {
    let until = Instant::now() + timeout;
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)]
    let mut child = cmd.spawn()?;
    #[cfg(windows)]
    let (mut child, job) = job::Job::spawn(cmd)?;
    let stdout = probe_pipe(child.stdout.take().unwrap());
    let stderr = probe_pipe(child.stderr.take().unwrap());
    let result = (|| -> Result<Output> {
        let recv = |rx: mpsc::Receiver<io::Result<Vec<u8>>>| {
            rx.recv_timeout(until.saturating_duration_since(Instant::now()))
                .map_err(|e| Error::Other(e.to_string()))?
                .map_err(Error::from)
        };
        let (stdout, stderr) = (recv(stdout)?, recv(stderr)?);
        // Keep the group leader unreaped while a descendant might still hold a pipe.
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Other("Command probe timed out".into()));
            }
            thread::sleep(left.min(Duration::from_millis(10)));
        }
    })();
    if result.is_err() {
        #[cfg(unix)]
        crate::os::kill(child.id(), false);
        #[cfg(windows)]
        job.kill();
        thread::spawn(move || _ = child.wait());
    }
    result
}

fn probe_pipe(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<io::Result<Vec<u8>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = tx.send(pipe.read_to_end(&mut bytes).map(|_| bytes));
    });
    rx
}

pub struct Spec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    /// The whole env, nothing inherited.
    pub env: Vec<(String, OsString)>,
    /// Retained until the child is reaped.
    pub temporary_dir: Option<Arc<tempfile::TempDir>>,
}

pub type StderrSink = Box<dyn FnMut(&[u8]) + Send>;

/// Released after the process is reaped.
pub type ExitGuard = Arc<dyn Send + Sync>;

/// A running process; its exit is waited for on a thread of its own.
pub struct Proc {
    pid: u32,
    tree: Option<ProcessTree>,
    #[cfg(unix)]
    control: Option<io::PipeWriter>,
    pub stdin: Option<ChildStdin>,
    pub stdout: Option<ChildStdout>,
    #[cfg(windows)]
    job: Arc<job::Job>,
    exit: Arc<(Mutex<Option<ExitStatus>>, Condvar)>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stderr_done: Mutex<Option<mpsc::Receiver<()>>>,
}

impl Proc {
    pub fn spawn(spec: &Spec) -> Result<Proc> {
        Self::start(spec, Self::command(spec), None, None, None, None, vec![])
    }

    pub fn spawn_logged(spec: &Spec, redact: Vec<String>, on_stderr: StderrSink) -> Result<Proc> {
        Self::start(
            spec,
            Self::command(spec),
            None,
            None,
            None,
            Some(on_stderr),
            redact,
        )
    }

    pub fn spawn_redacted(spec: &Spec, redact: Vec<String>) -> Result<Proc> {
        Self::start(spec, Self::command(spec), None, None, None, None, redact)
    }

    fn command(spec: &Spec) -> Command {
        let mut cmd = Command::new(&spec.program);
        crate::os::group(&mut cmd).args(&spec.args);
        cmd
    }

    /// The guard and temporary directory outlive the agent and its commands.
    pub fn spawn_guarded(spec: &Spec, exit_guard: Option<ExitGuard>) -> Result<Proc> {
        Self::spawn_agent(spec, exit_guard, None)
    }

    pub fn spawn_agent(
        spec: &Spec,
        exit_guard: Option<ExitGuard>,
        temp: Option<AgentTemp>,
    ) -> Result<Proc> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let (cmd, control) = leash::command(spec, temp.as_ref().map(|dir| &dir.lease))?;
            Self::start(spec, cmd, Some(control), exit_guard, temp, None, vec![])
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        Self::start(
            spec,
            Self::command(spec),
            None,
            exit_guard,
            temp,
            None,
            vec![],
        )
    }

    fn start(
        spec: &Spec,
        mut cmd: Command,
        _control: Option<io::PipeWriter>,
        exit_guard: Option<ExitGuard>,
        temp: Option<AgentTemp>,
        on_stderr: Option<StderrSink>,
        redact: Vec<String>,
    ) -> Result<Proc> {
        cmd.current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = unbusy(|| cmd.spawn())?;
        #[cfg(windows)]
        let job = match job::Job::new(std::os::windows::io::AsRawHandle::as_raw_handle(&child)) {
            Ok(job) => Arc::new(job),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.into());
            }
        };
        let stderr = Arc::new(Mutex::new(vec![]));
        let (stderr_done, drained) = mpsc::channel();
        if let Some(mut pipe) = child.stderr.take() {
            let tail = stderr.clone();
            thread::spawn(move || {
                let mut sink = on_stderr;
                let mut emit = |bytes: &[u8]| {
                    if let Some(sink) = sink.as_mut() {
                        sink(bytes);
                    }
                    let mut t = tail.lock().unwrap();
                    t.extend_from_slice(bytes);
                    let over = t.len().saturating_sub(TAIL);
                    t.drain(..over);
                };
                if redact.is_empty() {
                    let mut buf = [0; 4096];
                    while let Ok(n @ 1..) = pipe.read(&mut buf) {
                        emit(&buf[..n]);
                    }
                } else {
                    drain_redacted(pipe, &redact, emit);
                }
                drop(stderr_done);
            });
        }
        let (pid, stdin, stdout) = (child.id(), child.stdin.take(), child.stdout.take());
        let tree = ProcessTree::new(pid);
        let exit = Arc::new((Mutex::new(None), Condvar::new()));
        let done = exit.clone();
        let temporary_dir = spec.temporary_dir.clone();
        #[cfg(windows)]
        let child_job = job.clone();
        thread::spawn(move || {
            let status = child.wait();
            #[cfg(windows)]
            {
                child_job.kill();
                while child_job.active() {
                    thread::sleep(Duration::from_millis(50));
                }
            }
            drop(temporary_dir);
            drop(temp);
            let (lock, cvar) = &*done;
            *lock.lock().unwrap() = Some(status.unwrap_or_else(|_| failed()));
            cvar.notify_all();
            drop(exit_guard);
        });
        Ok(Proc {
            pid,
            tree,
            #[cfg(unix)]
            control: _control,
            stdin,
            stdout,
            #[cfg(windows)]
            job,
            exit,
            stderr,
            stderr_done: Mutex::new(Some(drained)),
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn process_tree(&self) -> Option<ProcessTree> {
        self.tree
    }

    /// The exit, once there is one within `timeout`.
    pub fn wait(&self, timeout: Duration) -> Option<ExitStatus> {
        let (lock, cvar) = &*self.exit;
        let guard = lock.lock().unwrap();
        let (guard, _) = cvar
            .wait_timeout_while(guard, timeout, |s| s.is_none())
            .unwrap();
        *guard
    }

    /// Whether anything of its group runs; on Windows the job ends the rest once it has exited.
    pub fn running(&self) -> bool {
        #[cfg(unix)]
        {
            if self.control.is_some() {
                return self.exit.0.lock().unwrap().is_none();
            }
            unsafe { libc::killpg(self.pid as i32, 0) == 0 }
        }
        #[cfg(windows)]
        return self.exit.0.lock().unwrap().is_none();
    }

    /// Kills what runs of its process group.
    pub fn kill(&self) {
        self.signal(false);
    }

    /// Asks what runs of its process group to end; on Windows it kills.
    pub fn term(&self) {
        self.signal(true);
    }

    fn signal(&self, term: bool) {
        #[cfg(unix)]
        if let Some(mut control) = self.control.as_ref() {
            use std::io::Write;
            let _ = control.write_all(if term { b"T" } else { b"K" });
        } else if self.running() {
            crate::os::kill(self.pid, term);
        }
        #[cfg(windows)]
        {
            let _ = term;
            self.job.kill();
        }
    }

    /// The end of what it wrote to stderr.
    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.lock().unwrap()).into_owned()
    }

    /// The stderr tail after exit, with a bounded wait for the reader.
    pub fn stderr_after_exit(&self) -> String {
        if let Some(drained) = self.stderr_done.lock().unwrap().take() {
            // A descendant can keep the pipe open.
            let _ = drained.recv_timeout(Duration::from_secs(1));
        }
        self.stderr()
    }
}

/// `spawn` again while the program is busy: on Linux a file just written stays busy for exec
/// while another thread's fork still holds its write fd.
fn unbusy<T>(mut spawn: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for ms in [10, 40, 160, 640] {
        match spawn() {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy => {
                thread::sleep(Duration::from_millis(ms))
            }
            r => return r,
        }
    }
    spawn()
}

/// A status for a wait that failed, which only an invariant breach causes.
fn failed() -> ExitStatus {
    #[cfg(unix)]
    return std::os::unix::process::ExitStatusExt::from_raw(1 << 8);
    #[cfg(windows)]
    return std::os::windows::process::ExitStatusExt::from_raw(1);
}

fn drain_redacted(mut reader: impl Read, redact: &[String], mut emit: impl FnMut(&[u8])) {
    let max_len = redact.iter().map(String::len).max().unwrap_or(0);
    let overlap = max_len.saturating_sub(1);
    let window = 16 * 1024 + max_len;
    let mut buf = [0; 4096];
    let mut pending = Vec::new();
    while let Ok(n @ 1..) = reader.read(&mut buf) {
        pending.extend_from_slice(&buf[..n]);
        loop {
            if let Some(i) = pending.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = pending.drain(..=i).collect();
                let clean = crate::processes::redact_str(&String::from_utf8_lossy(&line), redact);
                emit(clean.as_bytes());
            } else if pending.len() >= window {
                // Keep any trailing incomplete UTF-8 sequence whole for the next read.
                let mut split = pending.len();
                while split > 0 && pending.len() - split < 3 && (pending[split - 1] & 0xC0) == 0x80
                {
                    split -= 1;
                }
                if split > 0
                    && std::str::from_utf8(&pending[split - 1..])
                        .is_err_and(|e| e.error_len().is_none())
                {
                    split -= 1;
                } else {
                    split = pending.len();
                }
                let tail = pending.split_off(split);
                let clean =
                    crate::processes::redact_str(&String::from_utf8_lossy(&pending), redact);
                let cut = clean.floor_char_boundary(clean.len().saturating_sub(overlap));
                emit(&clean.as_bytes()[..cut]);
                pending.clear();
                pending.extend_from_slice(&clean.as_bytes()[cut..]);
                pending.extend_from_slice(&tail);
                break;
            } else {
                break;
            }
        }
    }
    if !pending.is_empty() {
        let clean = crate::processes::redact_str(&String::from_utf8_lossy(&pending), redact);
        emit(clean.as_bytes());
    }
}

#[cfg(windows)]
pub(crate) mod job {
    use std::io;
    use std::os::windows::io::{AsRawHandle, RawHandle};
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, RtlNtStatusToDosError};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, CREATE_SUSPENDED};

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: HANDLE) -> i32;
    }

    /// Kills every process still in it when dropped.
    pub struct Job(HANDLE);

    // SAFETY: a job handle can be used and closed from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn spawn(cmd: &mut Command) -> io::Result<(Child, Job)> {
            // The CLI must join the job before it can start any children.
            let mut child = cmd
                .creation_flags(CREATE_SUSPENDED | CREATE_NO_WINDOW)
                .spawn()?;
            let handle = child.as_raw_handle();
            match Self::new(handle).and_then(|job| {
                let status = unsafe { NtResumeProcess(handle) };
                if status < 0 {
                    return Err(io::Error::from_raw_os_error(
                        unsafe { RtlNtStatusToDosError(status) } as i32,
                    ));
                }
                Ok(job)
            }) {
                Ok(job) => Ok((child, job)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    Err(e)
                }
            }
        }

        /// A job with the process `child` in it. Its own children join it as they start; any it
        /// started before this call stay out.
        pub fn new(child: RawHandle) -> std::io::Result<Job> {
            // SAFETY: the handles are ours; `info` outlives the call that reads it.
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if job.is_null() {
                    return Err(std::io::Error::last_os_error());
                }
                let job = Job(job);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                );
                if set == 0 || AssignProcessToJobObject(job.0, child as _) == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }

    impl Job {
        /// Whether a process of it runs.
        pub fn active(&self) -> bool {
            // SAFETY: `info` outlives the call that writes it.
            unsafe {
                let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                let ok = QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                );
                ok != 0 && info.ActiveProcesses > 0
            }
        }

        /// Ends every process of it.
        pub fn kill(&self) {
            // SAFETY: the handle is ours.
            unsafe { TerminateJobObject(self.0, 1) };
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: closes the handle `new` opened, once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_env_holds_only_allowed_names_and_the_extra_ones_that_are_set() {
        let parent = |k: &str| match k {
            "HOME" | "PATH" | "ANTHROPIC_BASE_URL" | "AWS_SECRET_ACCESS_KEY" | "GITHUB_TOKEN" => {
                Some(OsString::from(format!("{k}-value")))
            }
            _ => None,
        };
        let env = env(&["ANTHROPIC_BASE_URL", "ANTHROPIC_API_KEY"], parent);
        let names: Vec<_> = env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["PATH", "HOME", "ANTHROPIC_BASE_URL"]);
        assert_eq!(env[2].1, "ANTHROPIC_BASE_URL-value");
    }

    #[test]
    fn the_parent_takes_path_from_the_login_shell_and_core_vars_first() {
        let env = Env {
            path: "/login/bin".into(),
            vars: vec![("HOME".into(), "/sandbox/home".into())],
            ..Default::default()
        };
        let get = parent(&env);
        assert_eq!(get("PATH").unwrap(), "/login/bin");
        assert_eq!(get("HOME").unwrap(), "/sandbox/home");
        assert_eq!(get("DETACHED_NEVER_SET_ANYWHERE"), None);
    }

    #[test]
    fn display_env_overrides_display_variables_for_agents() {
        let env = Env {
            path: "/bin".into(),
            vars: vec![("DISPLAY".into(), ":99".into())],
            display: Some(crate::owner::DisplayEnv {
                wayland_display: Some("wayland-1".into()),
                x11_display: None,
                xdg_runtime_dir: Some("/run/user/1000".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let get = parent(&env);
        assert_eq!(get("WAYLAND_DISPLAY").unwrap(), "wayland-1");
        assert_eq!(get("XDG_RUNTIME_DIR").unwrap(), "/run/user/1000");
        assert_eq!(get("DISPLAY"), None);
        let built = super::env(&[], get);
        let find = |k: &str| {
            built
                .iter()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.as_os_str())
        };
        assert_eq!(
            find("WAYLAND_DISPLAY"),
            Some(std::ffi::OsStr::new("wayland-1"))
        );
        assert_eq!(
            find("XDG_RUNTIME_DIR"),
            Some(std::ffi::OsStr::new("/run/user/1000"))
        );
        assert_eq!(find("DISPLAY"), None);
    }

    #[test]
    fn a_temporary_directory_stays_until_the_child_exits() {
        let dir = Arc::new(crate::backend::probe_dir().unwrap());
        let cwd = dir.path().to_path_buf();
        let mut proc = Proc::spawn(&Spec {
            program: crate::testutil::claude::fake(),
            args: vec![],
            cwd: cwd.clone(),
            env: env(&["CLAUDE_CONFIG_DIR"], |k| match k {
                "CLAUDE_CONFIG_DIR" => Some(cwd.clone().into_os_string()),
                _ => std::env::var_os(k),
            }),
            temporary_dir: Some(dir),
        })
        .unwrap();
        assert!(cwd.is_dir());
        drop(proc.stdin.take());
        assert!(proc.wait(Duration::from_secs(10)).unwrap().success());
        assert!(!cwd.exists());
    }

    #[test]
    fn a_busy_program_is_spawned_again_and_another_error_is_not() {
        let mut calls = 0;
        let busy = unbusy(|| {
            calls += 1;
            match calls {
                1 | 2 => Err(io::ErrorKind::ExecutableFileBusy.into()),
                _ => Ok(calls),
            }
        });
        assert_eq!(busy.unwrap(), 3);

        let mut calls = 0;
        let missing = unbusy(|| -> io::Result<()> {
            calls += 1;
            Err(io::ErrorKind::NotFound.into())
        });
        assert_eq!(
            (missing.unwrap_err().kind(), calls),
            (io::ErrorKind::NotFound, 1)
        );
    }

    #[test]
    fn drain_redacted_masks_secrets_straddling_overlong_line_window() {
        let secret = "SECRET_TOKEN_9876543210";
        let utf8_secret = "k€y_§ecret_value";
        let redact = crate::processes::redactions([secret, utf8_secret]);

        // Reads are 4096 bytes; the first flush hits at 5 * 4096 (20480), the second at 10 * 4096
        // (40960). Straddle `secret` across 20480 and `utf8_secret`'s 3-byte `€` across 40960.
        let mut payload = vec![b'a'; 5 * 4096 - 7];
        payload.extend_from_slice(secret.as_bytes());
        payload.resize(10 * 4096 - 2, b'b');
        payload.extend_from_slice(utf8_secret.as_bytes());
        payload.extend_from_slice(b"tail");

        let mut out = Vec::new();
        drain_redacted(io::Cursor::new(&payload), &redact, |chunk| {
            out.extend_from_slice(chunk);
        });
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("SECRET_"), "{text}");
        assert!(!text.contains("9876543210"), "{text}");
        assert!(!text.contains("§ecret"), "{text}");
        assert!(!text.contains("k€y_"), "{text}");
        assert!(!text.contains('\u{FFFD}'), "corrupted UTF-8 in {text}");
        assert_eq!(text.matches("[redacted]").count(), 2);
        assert!(text.ends_with("tail"));
    }

    #[test]
    fn read_line_decodes_bad_utf8_lossily_and_rejects_oversized_lines() {
        let mut input = io::Cursor::new(b"first\r\nbad \xff byte\nlast".as_slice());
        let mut buf = Vec::new();
        assert_eq!(
            read_line(&mut input, &mut buf).unwrap().as_deref(),
            Some("first")
        );
        assert_eq!(
            read_line(&mut input, &mut buf).unwrap().as_deref(),
            Some("bad \u{FFFD} byte")
        );
        assert_eq!(
            read_line(&mut input, &mut buf).unwrap().as_deref(),
            Some("last")
        );
        assert_eq!(read_line(&mut input, &mut buf).unwrap(), None);

        let oversized = vec![b'x'; MAX_LINE + 1];
        let err = read_line(&mut io::Cursor::new(oversized), &mut buf).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("32 MiB"));
    }
}
