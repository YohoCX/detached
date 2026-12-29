#[cfg(target_os = "macos")]
mod macos;
mod wsl;

pub(crate) use wsl::WSL_LEASH;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) use unix::command;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix::run_agent_leash;

#[cfg(any(target_os = "linux", target_os = "macos"))]
mod unix {
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::fs::File;
    use std::io::{self, Read};
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{Command, ExitStatus};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::time::{Duration, Instant};

    use super::super::{GRACE, Spec, unbusy};
    use crate::os::ProcessTree;

    const FLAG: &str = "--detached-agent-leash";
    const TICK: Duration = Duration::from_millis(100);
    static HUP: AtomicBool = AtomicBool::new(false);
    static SIGCHLD_FD: AtomicI32 = AtomicI32::new(-1);
    #[cfg(any(test, feature = "testutil"))]
    static HOST_ENTRY: AtomicBool = AtomicBool::new(false);

    pub(in crate::proc) fn command(
        spec: &Spec,
        lease: Option<&File>,
    ) -> io::Result<(Command, io::PipeWriter)> {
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
        // An update replaces the file under the running app.
        #[cfg(target_os = "linux")]
        let mut cmd = Command::new("/proc/self/exe");
        #[cfg(target_os = "linux")]
        cmd.arg0(std::env::args_os().next().unwrap_or_default());
        #[cfg(target_os = "macos")]
        let mut cmd = Command::new(std::env::current_exe()?);
        #[cfg(any(test, feature = "testutil"))]
        if !HOST_ENTRY.load(Ordering::Relaxed) {
            // Rust's test harness has its own main and cannot dispatch the leash.
            cmd = Command::new(crate::testutil::agent_host());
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
        let (sig_r, _sig_w) = install_signals()?;
        let control = unsafe { io::PipeReader::from_raw_fd(3) };
        let root = ProcessTree::new(std::process::id())
            .ok_or_else(|| io::Error::other("cannot identify agent supervisor"))?;
        #[cfg(target_os = "linux")]
        let status = supervise_linux(cmd, root, control, sig_r)?;
        #[cfg(target_os = "macos")]
        let status = supervise_macos(cmd, root, control, sig_r)?;
        SIGCHLD_FD.store(-1, Ordering::Release);
        Ok(status)
    }

    fn install_signals() -> io::Result<(io::PipeReader, io::PipeWriter)> {
        fn wake() {
            let fd = SIGCHLD_FD.load(Ordering::Acquire);
            if fd >= 0 {
                let b = 0u8;
                unsafe {
                    let err = crate::os::errno_ptr();
                    let saved = *err;
                    libc::write(fd, (&raw const b).cast(), 1);
                    *err = saved;
                }
            }
        }
        extern "C" fn hangup(_: libc::c_int) {
            HUP.store(true, Ordering::Relaxed);
            wake();
        }
        extern "C" fn child_exited(_: libc::c_int) {
            wake();
        }
        let (sig_r, sig_w) = io::pipe()?;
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
        Ok((sig_r, sig_w))
    }

    #[cfg(target_os = "linux")]
    fn supervise_linux(
        mut cmd: Command,
        root: ProcessTree,
        mut control: io::PipeReader,
        mut sig_r: io::PipeReader,
    ) -> io::Result<ExitStatus> {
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
        let child = unbusy(|| cmd.spawn())?;
        let agent = child.id() as i32;
        let mut status = None;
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
            if let Some(start) = term_at
                && now >= start
            {
                force |= now >= start + GRACE;
                let live = signal_owned(root.descendants(), force, &mut signalled);
                if no_children
                    && !live
                    && let Some(status) = status
                {
                    return Ok(status);
                }
            }
            if unsafe { libc::poll(polls.as_mut_ptr(), 2, TICK.as_millis() as i32) } > 0 {
                if polls[1].revents & libc::POLLIN != 0 {
                    drain_pipe(&mut sig_r);
                }
                if polls[0].revents != 0 && !read_control(&mut control, &mut term_at, &mut force) {
                    polls[0].fd = -1;
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    fn supervise_macos(
        mut cmd: Command,
        root: ProcessTree,
        mut control: io::PipeReader,
        mut sig_r: io::PipeReader,
    ) -> io::Result<ExitStatus> {
        let (eof_r, eof_w) = io::pipe()?;
        let mut tracker =
            super::macos::Tracker::new(root, control.as_raw_fd(), sig_r.as_raw_fd(), eof_r)?;
        cmd.stdin(std::process::Stdio::piped());
        let mut child = unbusy(|| cmd.spawn())?;
        let agent = child.id() as i32;
        tracker.watch(child.id());
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing piped agent stdin"))?;
        let (send, eof) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut stdin);
            // Keep stdin open until the supervisor records children that EOF can orphan.
            let _ = send.send(stdin);
            drop(eof_w);
        });
        let mut status = None;
        let mut sample = Instant::now() + Duration::from_secs(1);
        let mut term_at = None;
        let mut force = false;
        let mut signalled = HashSet::new();
        loop {
            let no_children = reap(agent, &mut status)?;
            let now = Instant::now();
            if status.is_some() || HUP.load(Ordering::Relaxed) {
                term_at = Some(term_at.unwrap_or(now).min(now));
            }
            if now >= sample {
                tracker.scan_all();
                sample = now + Duration::from_secs(1);
            }
            if let Some(start) = term_at
                && now >= start
            {
                force |= now >= start + GRACE;
                let live = signal_owned(tracker.owned(), force, &mut signalled);
                if no_children
                    && !live
                    && let Some(status) = status
                {
                    return Ok(status);
                }
            }
            let ready = tracker.wait(TICK);
            if ready.sigchld {
                drain_pipe(&mut sig_r);
                tracker.scan_all();
            }
            if ready.eof {
                tracker.drop_eof();
                tracker.scan_all();
                drop(eof.try_recv().ok());
            }
            if ready.control && !read_control(&mut control, &mut term_at, &mut force) {
                tracker.drop_control();
            }
        }
    }

    fn signal_owned(
        owned: impl IntoIterator<Item = ProcessTree>,
        force: bool,
        signalled: &mut HashSet<ProcessTree>,
    ) -> bool {
        let mut live = false;
        for id in owned {
            live = true;
            if force || signalled.insert(id) {
                id.signal(if force { libc::SIGKILL } else { libc::SIGTERM });
            }
        }
        live
    }

    fn drain_pipe(pipe: &mut io::PipeReader) {
        let mut buf = [0u8; 64];
        while pipe.read(&mut buf).is_ok_and(|n| n > 0) {}
    }

    fn read_control(
        control: &mut io::PipeReader,
        term_at: &mut Option<Instant>,
        force: &mut bool,
    ) -> bool {
        let mut byte = [0];
        match control.read(&mut byte) {
            Ok(1) => {
                *force |= byte == *b"K";
                let now = Instant::now();
                *term_at = Some(term_at.unwrap_or(now).min(now));
                true
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => true,
            _ => {
                // Give the agent time to finish on protocol EOF after a host exit.
                term_at.get_or_insert_with(|| Instant::now() + GRACE);
                false
            }
        }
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
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::time::Duration;

    use crate::proc::{Proc, Spec};

    fn spawn_detached_grandchild(mode: &str) -> (Proc, u32) {
        crate::testutil::need_perl();
        let perl = r#"use POSIX qw(setsid);
my $deaf = $ARGV[0] eq "deaf";
pipe(my $r, my $w) or die $!;
my $pid = fork();
die $! unless defined $pid;
if ($pid) {
    close $w;
    my $gc = <$r>;
    print $gc;
    exit 0;
}
close $r;
setsid() >= 0 or die $!;
$SIG{TERM} = "IGNORE" if $deaf;
print $w "$$\n";
close $w;
close STDIN;
close STDOUT;
close STDERR;
sleep 60;"#;
        let mut proc = Proc::spawn_guarded(
            &Spec {
                program: PathBuf::from("/bin/sh"),
                args: [
                    "-c",
                    "read -r _; perl -e \"$1\" \"$2\"; echo orphaned; cat >/dev/null",
                    "agent",
                    perl,
                    mode,
                ]
                .map(Into::into)
                .to_vec(),
                cwd: std::env::temp_dir(),
                env: crate::proc::env(&[], |k| std::env::var_os(k)),
                temporary_dir: None,
            },
            None,
        )
        .unwrap();
        writeln!(proc.stdin.as_mut().unwrap(), "go").unwrap();
        let mut lines = BufReader::new(proc.stdout.take().unwrap()).lines();
        let gc: u32 = lines.next().unwrap().unwrap().trim().parse().unwrap();
        assert_eq!(lines.next().unwrap().unwrap(), "orphaned");
        assert!(crate::testutil::alive(gc));
        assert_eq!(
            unsafe { libc::getsid(gc as libc::pid_t) },
            gc as libc::pid_t
        );
        (proc, gc)
    }

    #[test]
    fn a_detached_grandchild_ends_when_the_agent_exits() {
        let (mut proc, gc) = spawn_detached_grandchild("term");
        drop(proc.stdin.take());
        let status = proc
            .wait(crate::testutil::scaled(Duration::from_secs(10)))
            .unwrap();
        assert!(status.success(), "{status:?}");
        assert!(!crate::testutil::alive(gc));
    }

    #[test]
    fn a_detached_grandchild_deaf_to_term_ends_when_killed() {
        let (proc, gc) = spawn_detached_grandchild("deaf");
        proc.kill();
        assert!(
            proc.wait(crate::testutil::scaled(Duration::from_secs(10)))
                .is_some()
        );
        assert!(!crate::testutil::alive(gc));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_agent_starts_after_an_update_replaced_the_app() {
        use std::process::{Command, Stdio};

        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("detached");
        std::fs::copy(crate::testutil::agent_host(), &app).unwrap();
        let mut host = Command::new(&app);
        host.args(["--host", "/bin/echo", "the agent runs"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        let mut host = crate::proc::unbusy(|| host.spawn()).unwrap();
        let mut out = BufReader::new(host.stdout.take().unwrap()).lines();
        assert_eq!(out.next().unwrap().unwrap(), "ready");
        std::fs::remove_file(&app).unwrap();
        std::fs::write(&app, "the next version").unwrap();
        drop(host.stdin.take());
        assert_eq!(out.next().unwrap().unwrap(), "the agent runs");
        assert!(host.wait().unwrap().success());
    }
}
