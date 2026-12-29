//! What differs between Unix and Windows: process groups, local and UTC time, opening a path.

use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::error::Result;

mod dirs;
mod front;
mod hardlink;
mod memory;
mod open;
pub mod ports;
mod process;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod sigterm;
mod sleep;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod terminal_session;
mod version;
#[cfg(unix)]
pub use dirs::ensure_private_dir;
pub use dirs::{cache_dir, config_dir, data_dir, data_local_dir, home_dir};
pub use hardlink::is_hardlinked;
pub use memory::{Memory, memory};
pub use open::open_path;
#[cfg(target_os = "macos")]
pub(crate) use process::child_pids;
#[cfg(windows)]
pub(crate) use process::environment;
pub use process::{ProcessSampler, ProcessSnapshot, ProcessTree, ProcessUsage};
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use sigterm::Sigterm;
pub use sleep::{IdleSleepInhibitor, KeepAwake};
pub use version::version;

/// Starts the child in its own process group, so `kill` takes its children too; on Windows also
/// without a console window.
pub fn group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0)
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        const CREATE_NO_WINDOW: u32 = 0x800_0000;
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)
    }
}

/// Starts the child in a new session so it survives its parent's exit or crash.
#[cfg(unix)]
pub fn detach_session(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and is the only child-side operation.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

/// Signals the group of `pid` started by `group`. `term` asks politely, which lets git remove its
/// lock files; `!term` force-kills. Windows cannot ask a windowless console process, so there
/// `term` does nothing and the process is left to finish.
pub fn kill(pid: u32, term: bool) {
    if pid == 0 || pid > i32::MAX as u32 {
        return;
    }
    #[cfg(unix)]
    unsafe {
        libc::killpg(pid as i32, if term { libc::SIGTERM } else { libc::SIGKILL })
    };
    #[cfg(windows)]
    if !term {
        use std::process::Stdio;
        let _ = group(Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Unix seconds.
pub fn now() -> i64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| d.as_secs() as i64)
}

/// Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn boot_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        let id = id.trim();
        (!id.is_empty()).then(|| id.to_owned())
    }
    #[cfg(target_os = "macos")]
    {
        let mut boot: libc::timeval = unsafe { std::mem::zeroed() };
        let mut len = size_of_val(&boot);
        let status = unsafe {
            libc::sysctlbyname(
                c"kern.boottime".as_ptr(),
                (&raw mut boot).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (status == 0 && boot.tv_sec != 0).then(|| format!("{}.{}", boot.tv_sec, boot.tv_usec))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    None
}

/// Unix time `t` in the local time zone.
pub fn local(t: i64) -> libc::tm {
    // SAFETY: only writes into the zeroed `tm` we own.
    unsafe {
        let mut tm = std::mem::zeroed();
        #[cfg(unix)]
        libc::localtime_r(&t, &mut tm);
        #[cfg(windows)]
        libc::localtime_s(&mut tm, &t);
        tm
    }
}

/// Unix time `t` in UTC.
pub fn utc(t: i64) -> libc::tm {
    // SAFETY: only writes into the zeroed `tm` we own.
    unsafe {
        let mut tm = std::mem::zeroed();
        #[cfg(unix)]
        libc::gmtime_r(&t, &mut tm);
        #[cfg(windows)]
        libc::gmtime_s(&mut tm, &t);
        tm
    }
}

#[cfg(any(windows, test))]
fn strip_verbatim_drive(path: &Path) -> &Path {
    if let Some(s) = path.to_str().and_then(|s| s.strip_prefix(r"\\?\"))
        && let [drive, b':', ..] = s.as_bytes()
        && drive.is_ascii_alphabetic()
    {
        Path::new(s)
    } else {
        path
    }
}

/// `p` real, and on Windows without the `\\?\` that `canonicalize` adds to a drive path.
pub fn canonical(p: &Path) -> std::io::Result<PathBuf> {
    let p = p.canonicalize()?;
    #[cfg(windows)]
    {
        let stripped = strip_verbatim_drive(&p);
        if stripped.as_os_str() != p.as_os_str() {
            return Ok(stripped.to_path_buf());
        }
    }
    Ok(p)
}

/// Canonicalizes the deepest existing ancestor of `path` so removed paths still match symlinks.
pub fn real(path: &Path) -> PathBuf {
    for parent in path.ancestors() {
        if let Ok(real) = canonical(parent)
            && let Ok(remainder) = path.strip_prefix(parent)
        {
            return if remainder.as_os_str().is_empty() {
                real
            } else {
                lexical(&real.join(remainder))
            };
        }
    }
    lexical(path)
}

/// `path` without `.` and `..`, read from its text alone.
pub(crate) fn lexical(path: &Path) -> PathBuf {
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => drop(clean.pop()),
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    clean
}

/// Makes a rename in `dir` durable; Windows opens no folder as a file and needs no such sync.
pub fn sync_dir(dir: &Path) -> std::io::Result<()> {
    match cfg!(unix) {
        true => crate::store::flush(&std::fs::File::open(dir)?),
        false => Ok(()),
    }
}

#[cfg(any(target_os = "linux", all(test, unix)))]
fn file_uri(path: &Path) -> Result<String> {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;

    let abs = std::path::absolute(path)?;
    let mut uri = String::from("file://");
    for &b in abs.as_os_str().as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => {
                uri.push(b as char);
            }
            // Encode every other byte (including `,` and `'`) so both dbus-send and gdbus take it verbatim.
            _ => {
                let _ = write!(uri, "%{b:02X}");
            }
        }
    }
    Ok(uri)
}

#[cfg(target_os = "linux")]
fn show_in_file_manager(path: &Path) -> bool {
    use std::process::Stdio;

    let Ok(uri) = file_uri(path) else {
        return false;
    };
    let run = |cmd: &mut Command| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    };
    match run(Command::new("dbus-send").args([
        "--session",
        "--print-reply",
        "--reply-timeout=2000",
        "--dest=org.freedesktop.FileManager1",
        "/org/freedesktop/FileManager1",
        "org.freedesktop.FileManager1.ShowItems",
        &format!("array:string:{uri}"),
        "string:",
    ])) {
        Ok(status) => status.success(),
        Err(_) => run(Command::new("gdbus").args([
            "call",
            "--session",
            "--timeout",
            "2",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("['{uri}']"),
            "",
        ]))
        .is_ok_and(|s| s.success()),
    }
}

pub fn reveal_path(path: &Path, display: Option<&crate::owner::DisplayEnv>) -> Result<()> {
    #[cfg(not(windows))]
    let path = {
        path.symlink_metadata()?;
        std::path::absolute(path)?
    };
    #[cfg(target_os = "macos")]
    if Command::new("open")
        .arg("-R")
        .arg(&path)
        .status()?
        .success()
    {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if show_in_file_manager(&path) {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = display;
        let path = canonical(path)?;
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    open_path(path.parent().unwrap_or(&path), display)
}

/// The current user's numeric id.
#[cfg(unix)]
pub fn uid() -> u32 {
    // SAFETY: getuid cannot fail.
    unsafe { libc::getuid() }
}

/// The current user's effective numeric id.
#[cfg(unix)]
pub fn euid() -> u32 {
    // SAFETY: geteuid cannot fail.
    unsafe { libc::geteuid() }
}

/// The machine's name: $HOSTNAME, else the system's host name without a `.local` suffix.
pub fn host_name() -> Option<String> {
    let name = std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(sys_hostname)?;
    let name = name.trim();
    let name = name.strip_suffix(".local").unwrap_or(name);
    (!name.is_empty()).then(|| name.to_owned())
}

/// Raw OS hostname (keeping `.local` on macOS).
pub fn sys_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0 as libc::c_char; 256];
        // SAFETY: `buf` is valid for `buf.len()` bytes.
        if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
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
        std::env::var("COMPUTERNAME").ok()
    }
}

#[cfg(windows)]
pub(crate) fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(unix)]
pub(crate) fn is_executable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let Ok(cpath) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    path.is_file() && unsafe { libc::access(cpath.as_ptr(), libc::X_OK) } == 0
}

#[cfg(unix)]
fn account_shell() -> Option<String> {
    account_shell_for(unsafe { libc::getuid() })
}

#[cfg(unix)]
fn account_shell_for(uid: libc::uid_t) -> Option<String> {
    let mut len = match unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) } {
        n if n > 0 => n as usize,
        _ => 1024,
    };
    loop {
        let mut buf = vec![0 as libc::c_char; len];
        let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
        let mut out = std::ptr::null_mut();
        let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut out) };
        if rc == libc::ERANGE && len < 1 << 20 {
            len *= 2;
            continue;
        }
        if rc != 0 || out.is_null() || pwd.pw_shell.is_null() {
            return None;
        }
        return unsafe { std::ffi::CStr::from_ptr(pwd.pw_shell) }
            .to_str()
            .ok()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
}

#[cfg(all(unix, any(test, feature = "testutil")))]
static TEST_SHELL: std::sync::OnceLock<String> = std::sync::OnceLock::new();

#[cfg(all(unix, any(test, feature = "testutil")))]
pub fn pin_shell(shell: &str) {
    let _ = TEST_SHELL.set(shell.to_owned());
}

#[cfg(unix)]
pub fn login_shell() -> String {
    #[cfg(any(test, feature = "testutil"))]
    if let Some(shell) = TEST_SHELL.get() {
        return shell.clone();
    }
    let executable = |shell: String| is_executable(Path::new(&shell)).then_some(shell);
    let env = || std::env::var("SHELL").ok().and_then(executable);
    // Tests pin a plain shell; the account's own shell would load its rc files.
    if cfg!(any(test, feature = "e2e"))
        && let Some(shell) = env()
    {
        return shell;
    }
    choose_login_shell(|| account_shell().and_then(executable), env)
}

#[cfg(unix)]
fn choose_login_shell(
    account: impl FnOnce() -> Option<String>,
    env: impl FnOnce() -> Option<String>,
) -> String {
    account().or_else(env).unwrap_or_else(|| "/bin/sh".into())
}

#[cfg(all(test, unix))]
#[test]
fn file_uri_percent_encodes_special_and_non_ascii_bytes() {
    assert_eq!(
        file_uri(Path::new("/tmp/a_b-c.d~e/main.rs")).unwrap(),
        "file:///tmp/a_b-c.d~e/main.rs"
    );
    assert_eq!(
        file_uri(Path::new("/tmp/my dir/a,b#1%2'3\"?.txt")).unwrap(),
        "file:///tmp/my%20dir/a%2Cb%231%252%273%22%3F.txt"
    );
    assert_eq!(
        file_uri(Path::new("/tmp/café/notes.md")).unwrap(),
        "file:///tmp/caf%C3%A9/notes.md"
    );
}

#[cfg(all(test, unix))]
#[test]
fn login_shell_prefers_the_account_then_the_environment() {
    assert_eq!(
        choose_login_shell(
            || Some("/bin/fish".into()),
            || panic!("account has a shell")
        ),
        "/bin/fish"
    );
    assert_eq!(
        choose_login_shell(|| None, || Some("/bin/bash".into())),
        "/bin/bash"
    );
    assert_eq!(choose_login_shell(|| None, || None), "/bin/sh");
}

/// `script` for the system's shell: `sh -c`, or `cmd /C` on Windows.
pub fn shell(script: &str) -> Command {
    #[cfg(unix)]
    {
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg(script);
        cmd
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = Command::new("cmd");
        // cmd parses its own line, and only the first one: Rust's quoting would reach it as literal
        // quotes, and `/S` takes off the outer two.
        let lines: Vec<_> = script.lines().filter(|l| !l.trim().is_empty()).collect();
        cmd.args(["/D", "/S", "/C"])
            .raw_arg(format!("\"{}\"", lines.join(" & ")));
        cmd
    }
}

/// A terminal shell's processes, the shell and what it starts, for the memory they use.
pub struct Session {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    shutdown: terminal_session::Shutdown,
    #[cfg(unix)]
    sid: libc::pid_t,
    #[cfg(windows)]
    job: win::Job,
}

impl Session {
    /// `pid` leads its own session on Unix; on Windows it joins a new job, and so do its children.
    pub fn new(pid: u32) -> Session {
        Session {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            shutdown: terminal_session::Shutdown::default(),
            #[cfg(unix)]
            sid: pid as libc::pid_t,
            #[cfg(windows)]
            job: win::Job::new(pid),
        }
    }

    /// Whether process `pid` is the shell or one it started, still in its session or job.
    pub fn holds(&self, pid: u32) -> bool {
        #[cfg(unix)]
        return unsafe { libc::getsid(pid as libc::pid_t) } == self.sid;
        #[cfg(windows)]
        self.job.holds(pid)
    }

    pub fn before_reap(&self) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.shutdown.before_reap(self.sid);
    }

    /// Asks all of it to end and ends what still lives after `grace`; at once on Windows.
    pub fn terminate(&self, grace: std::time::Duration) {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        self.shutdown.terminate(self.sid, grace);
        #[cfg(windows)]
        let _ = (grace, self.job.terminate());
    }

    #[cfg(windows)]
    pub fn has_children(&self) -> bool {
        self.job.has_children()
    }

    /// Bytes in use: macOS phys_footprint, Linux Pss, Windows private bytes. None when unknown.
    pub fn memory(&self) -> Option<u64> {
        #[cfg(target_os = "macos")]
        {
            let footprint = |pid| {
                let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
                let p = (&raw mut info).cast();
                (unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, p) } == 0)
                    .then_some(info.ri_phys_footprint)
            };
            Some(
                session_pids(self.sid)
                    .into_iter()
                    .filter_map(footprint)
                    .sum(),
            )
        }
        #[cfg(target_os = "linux")]
        {
            let pss = |pid: libc::pid_t| {
                let s = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup")).ok()?;
                let kb = s.lines().find_map(|l| l.strip_prefix("Pss:"))?;
                kb.trim().trim_end_matches("kB").trim().parse::<u64>().ok()
            };
            Some(
                session_pids(self.sid)
                    .into_iter()
                    .filter_map(pss)
                    .sum::<u64>()
                    * 1024,
            )
        }
        #[cfg(windows)]
        {
            self.job.memory()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        None
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn session_pids(sid: libc::pid_t) -> Vec<libc::pid_t> {
    #[cfg(target_os = "macos")]
    let pids = {
        let n = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        let mut pids = vec![0 as libc::pid_t; n.max(0) as usize + 64];
        let bytes = (pids.len() * size_of::<libc::pid_t>()) as i32;
        let n = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        pids.truncate(n.max(0) as usize);
        pids.into_iter()
    };
    #[cfg(target_os = "linux")]
    let pids = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<libc::pid_t>().ok());
    pids.filter(|&p| p > 0 && unsafe { libc::getsid(p) } == sid)
        .collect()
}

#[cfg(target_os = "linux")]
pub(crate) unsafe fn errno_ptr() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
pub(crate) unsafe fn errno_ptr() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(windows)]
mod win {
    use std::ptr::null;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, IsProcessInJob,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JobObjectBasicAccountingInformation,
        JobObjectBasicProcessIdList, QueryInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_TERMINATE,
    };

    pub struct Job(HANDLE);

    // SAFETY: a job handle can be used and closed from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn new(pid: u32) -> Job {
            unsafe {
                let job = CreateJobObjectW(null(), null());
                if !job.is_null() {
                    let p = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, 0, pid);
                    if !p.is_null() {
                        AssignProcessToJobObject(job, p);
                        CloseHandle(p);
                    }
                }
                Job(job)
            }
        }

        pub fn holds(&self, pid: u32) -> bool {
            // A null job handle asks IsProcessInJob whether the process is in *any* job.
            if self.0.is_null() {
                return false;
            }
            unsafe {
                let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
                if p.is_null() {
                    return false;
                }
                let mut r = 0;
                let ok = IsProcessInJob(p, self.0, &mut r);
                CloseHandle(p);
                ok != 0 && r != 0
            }
        }

        pub fn terminate(&self) {
            if !self.0.is_null() {
                unsafe { TerminateJobObject(self.0, 1) };
            }
        }

        pub fn has_children(&self) -> bool {
            if self.0.is_null() {
                return false;
            }
            let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            unsafe {
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicAccountingInformation,
                    (&raw mut info).cast(),
                    size_of_val(&info) as u32,
                    std::ptr::null_mut(),
                ) != 0
                    && info.ActiveProcesses > 1
            }
        }

        pub fn memory(&self) -> Option<u64> {
            if self.0.is_null() {
                return None;
            }
            // The list's header, two u32s, then the ids; 1,023 of them is plenty for one shell.
            let mut buf = [0usize; 1024];
            let ok = unsafe {
                let size = size_of_val(&buf) as u32;
                QueryInformationJobObject(
                    self.0,
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast(),
                    size,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 {
                return None;
            }
            let n = buf[0] >> 32;
            let private = |pid: usize| unsafe {
                let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32);
                if p.is_null() {
                    return None;
                }
                let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
                let cb = size_of_val(&m) as u32;
                let ok =
                    GetProcessMemoryInfo(p, (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>(), cb);
                CloseHandle(p);
                (ok != 0).then_some(m.PrivateUsage as u64)
            };
            Some(
                buf[1..=n.min(1023)]
                    .iter()
                    .filter_map(|&p| private(p))
                    .sum(),
            )
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CloseHandle(self.0) };
            }
        }
    }

    #[test]
    fn null_job_handle_refuses_all_queries_and_drops_safely() {
        let job = Job(std::ptr::null_mut());
        assert!(!job.holds(std::process::id()));
        assert!(!job.has_children());
        assert_eq!(job.memory(), None);
        job.terminate();
        drop(job);
    }
}

#[cfg(all(test, windows))]
mod session_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kill_refuses_zero_and_overflow_pids() {
        kill(0, true);
        kill(0, false);
        kill(u32::MAX, true);
        kill(u32::MAX, false);
    }

    #[test]
    fn strip_verbatim_drive_strips_drive_prefix_only() {
        assert_eq!(
            strip_verbatim_drive(Path::new(r"\\?\C:\Users\alice\file.txt")),
            Path::new(r"C:\Users\alice\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new(r"\\?\UNC\server\share\file.txt")),
            Path::new(r"\\?\UNC\server\share\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new(r"C:\Users\alice\file.txt")),
            Path::new(r"C:\Users\alice\file.txt")
        );
        assert_eq!(
            strip_verbatim_drive(Path::new("/tmp/file.txt")),
            Path::new("/tmp/file.txt")
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_hostname_and_executable_check_work() {
        use std::os::unix::fs::PermissionsExt;

        assert!(sys_hostname().is_some_and(|h| !h.is_empty()));
        assert!(account_shell_for(0).is_some_and(|s| !s.is_empty() && Path::new(&s).is_absolute()));
        if let Some(shell) = account_shell() {
            assert!(!shell.is_empty() && Path::new(&shell).is_absolute());
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool");
        std::fs::write(&file, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(!is_executable(&file));
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(is_executable(&file));
    }
}
