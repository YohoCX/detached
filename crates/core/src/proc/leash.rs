use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

use super::{GRACE, Spec, unbusy};
use crate::os::ProcessTree;

const FLAG: &str = "--detached-agent-leash";
const TICK: Duration = Duration::from_millis(100);
static HUP: AtomicBool = AtomicBool::new(false);
static SIGCHLD_FD: AtomicI32 = AtomicI32::new(-1);
#[cfg(any(test, feature = "testutil"))]
static HOST_ENTRY: AtomicBool = AtomicBool::new(false);

pub(super) fn command(spec: &Spec, lease: Option<&File>) -> io::Result<(Command, io::PipeWriter)> {
    let (reader, writer) = io::pipe()?;
    let lease = lease
        .map(|lease| {
            let fd = unsafe { libc::fcntl(lease.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 4) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(unsafe { File::from_raw_fd(fd) })
        })
        .transpose()?;
    let mut cmd = Command::new(std::env::current_exe()?);
    #[cfg(any(test, feature = "testutil"))]
    if !HOST_ENTRY.load(Ordering::Relaxed) {
        // Rust's test harness has its own main and cannot dispatch the leash.
        static HOST: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
        cmd = Command::new(
            HOST.get_or_init(|| crate::testutil::bin("detached-core", "fake_agent_host")),
        );
    }
    cmd.arg(FLAG);
    if let Some(lease) = &lease {
        cmd.arg("--lease-fd").arg(lease.as_raw_fd().to_string());
    }
    cmd.arg(&spec.program)
        .args(spec.env.iter().map(|(name, _)| name))
        .arg("")
        .args(&spec.args);
    unsafe {
        cmd.pre_exec(move || {
            // dup2 leaves CLOEXEC set when the pipe already occupies fd 3.
            if libc::dup2(reader.as_raw_fd(), 3) < 0 || libc::fcntl(3, libc::F_SETFD, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            if let Some(lease) = &lease
                && libc::fcntl(lease.as_raw_fd(), libc::F_SETFD, 0) < 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    Ok((cmd, writer))
}

pub fn run_agent_leash() {
    #[cfg(any(test, feature = "testutil"))]
    HOST_ENTRY.store(true, Ordering::Relaxed);
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(FLAG.as_ref()) {
        return;
    }
    let status = run(args).unwrap_or_else(|e| {
        eprintln!("Agent launch failed: {e}");
        std::process::exit(127);
    });
    if let Some(signal) = status.signal() {
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
    }
    std::process::exit(status.code().unwrap_or(1));
}

fn run(mut args: impl Iterator<Item = OsString>) -> io::Result<ExitStatus> {
    let mut program = args.next().ok_or(io::ErrorKind::InvalidInput)?;
    let _lease = if program == "--lease-fd" {
        let fd: libc::c_int = args
            .next()
            .and_then(|arg| arg.to_str()?.parse().ok())
            .filter(|fd| *fd >= 4)
            .ok_or(io::ErrorKind::InvalidInput)?;
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        program = args.next().ok_or(io::ErrorKind::InvalidInput)?;
        Some(unsafe { File::from_raw_fd(fd) })
    } else {
        None
    };
    let mut cmd = Command::new(program);
    // Frameworks can add variables during supervisor startup.
    cmd.env_clear();
    for name in args.by_ref().take_while(|name| !name.is_empty()) {
        let value = std::env::var_os(&name).ok_or(io::ErrorKind::InvalidInput)?;
        cmd.env(name, value);
    }
    cmd.args(args);
    extern "C" fn hangup(_: libc::c_int) {
        HUP.store(true, Ordering::Relaxed);
    }
    extern "C" fn child_exited(_: libc::c_int) {
        let fd = SIGCHLD_FD.load(Ordering::Acquire);
        if fd >= 0 {
            let b = 0u8;
            unsafe {
                let err = errno_ptr();
                let saved = *err;
                libc::write(fd, (&raw const b).cast(), 1);
                *err = saved;
            }
        }
    }
    let (mut sig_r, sig_w) = io::pipe()?;
    for fd in [sig_r.as_raw_fd(), sig_w.as_raw_fd()] {
        if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    SIGCHLD_FD.store(sig_w.as_raw_fd(), Ordering::Release);
    unsafe {
        if libc::setsid() < 0 || libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
        libc::signal(
            libc::SIGCHLD,
            child_exited as *const () as libc::sighandler_t,
        );
        libc::signal(libc::SIGHUP, hangup as *const () as libc::sighandler_t);
    }
    let mut control = unsafe { io::PipeReader::from_raw_fd(3) };
    let sid = std::process::id();
    let root = ProcessTree::new(sid)
        .ok_or_else(|| io::Error::other("cannot identify agent supervisor"))?;
    #[cfg(target_os = "linux")]
    if unsafe {
        libc::prctl(
            libc::PR_SET_CHILD_SUBREAPER,
            1_usize,
            0_usize,
            0_usize,
            0_usize,
        )
    } < 0
    {
        return Err(io::Error::last_os_error());
    }
    #[cfg(target_os = "macos")]
    cmd.stdin(std::process::Stdio::piped());
    let child = unbusy(|| cmd.spawn())?;
    let agent = child.id() as i32;
    #[cfg(target_os = "macos")]
    let eof = {
        let mut stdin = child.stdin.expect("piped agent stdin");
        let (send, recv) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut stdin);
            // Keep stdin open until the supervisor records children that EOF can orphan.
            let _ = send.send(stdin);
        });
        recv
    };
    let mut status = None;
    #[cfg(target_os = "macos")]
    let mut escaped = HashSet::new();
    #[cfg(target_os = "macos")]
    let mut sample = Instant::now();
    let mut term_at = None;
    let mut force = false;
    let mut signalled = HashSet::new();
    let mut polls = [
        libc::pollfd {
            fd: control.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: sig_r.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        let no_children = reap(agent, &mut status)?;
        let now = Instant::now();
        if status.is_some() || HUP.load(Ordering::Relaxed) {
            term_at = Some(term_at.unwrap_or(now).min(now));
        }
        #[cfg(target_os = "macos")]
        {
            let stdin = eof.try_recv().ok();
            if stdin.is_some() || now >= sample || term_at.is_some() {
                remember_escaped(root, &mut escaped);
                sample = now + Duration::from_secs(1);
            }
            drop(stdin);
        }
        if let Some(start) = term_at
            && now >= start
        {
            force |= now >= start + GRACE;
            #[cfg(target_os = "linux")]
            let owned = root.descendants();
            #[cfg(target_os = "macos")]
            let owned = session_members(root).chain(escaped.iter().copied());
            let mut live = false;
            for id in owned {
                live = true;
                if force || signalled.insert(id) {
                    id.signal(if force { libc::SIGKILL } else { libc::SIGTERM });
                }
            }
            if no_children
                && !live
                && let Some(status) = status
            {
                SIGCHLD_FD.store(-1, Ordering::Release);
                return Ok(status);
            }
        }
        if unsafe { libc::poll(polls.as_mut_ptr(), 2, TICK.as_millis() as i32) } > 0 {
            if polls[1].revents & libc::POLLIN != 0 {
                let mut buf = [0u8; 64];
                while sig_r.read(&mut buf).is_ok_and(|n| n > 0) {}
            }
            if polls[0].revents != 0 {
                let mut byte = [0];
                match control.read(&mut byte) {
                    Ok(1) => {
                        force |= byte == *b"K";
                        let now = Instant::now();
                        term_at = Some(term_at.unwrap_or(now).min(now));
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    _ => {
                        // Give the agent time to finish on protocol EOF after a host exit.
                        polls[0].fd = -1;
                        term_at.get_or_insert_with(|| Instant::now() + GRACE);
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(target_os = "macos")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

fn reap(agent: i32, status: &mut Option<ExitStatus>) -> io::Result<bool> {
    loop {
        let mut raw = 0;
        match unsafe { libc::waitpid(-1, &mut raw, libc::WNOHANG) } {
            0 => return Ok(false),
            -1 => {
                let e = io::Error::last_os_error();
                match e.raw_os_error() {
                    Some(libc::ECHILD) => return Ok(true),
                    Some(libc::EINTR) => continue,
                    _ => return Err(e),
                }
            }
            pid if pid == agent => *status = Some(ExitStatus::from_raw(raw)),
            _ => {}
        }
    }
}

#[cfg(target_os = "macos")]
fn remember_escaped(root: ProcessTree, escaped: &mut HashSet<ProcessTree>) {
    // macOS reparents orphans to launchd, including children that started a new session.
    escaped.retain(|id| ProcessTree::new(id.pid) == Some(*id));
    let children: Vec<_> = std::iter::once(root)
        .chain(escaped.iter().copied())
        .flat_map(ProcessTree::descendants)
        .filter(|child| unsafe { libc::getsid(child.pid as i32) } != root.pid as i32)
        .collect();
    escaped.extend(children);
}

#[cfg(target_os = "macos")]
fn session_members(root: ProcessTree) -> impl Iterator<Item = ProcessTree> {
    let sid = root.pid as i32;
    crate::os::session_pids(sid)
        .into_iter()
        .filter(move |&pid| pid != sid)
        .filter_map(move |pid| {
            ProcessTree::new(pid as u32).filter(|_| unsafe { libc::getsid(pid) } == sid)
        })
}
