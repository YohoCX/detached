use std::io;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Default)]
pub(super) struct Shutdown(Mutex<bool>);

impl Shutdown {
    pub(super) fn before_reap(&self, sid: libc::pid_t) {
        if sid <= 0 {
            return;
        }
        // Keep the session ID reserved until all shutdown signals have been sent.
        let mut status = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
        loop {
            // SAFETY: status is writable, and WNOWAIT leaves this child waitable.
            if unsafe {
                libc::waitid(
                    libc::P_PID,
                    sid as libc::id_t,
                    status.as_mut_ptr(),
                    libc::WEXITED | libc::WNOWAIT,
                )
            } == 0
            {
                self.terminate(sid);
                return;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                *self.0.lock().unwrap() = true;
                return;
            }
        }
    }

    pub(super) fn terminate(&self, sid: libc::pid_t) {
        let mut ended = self.0.lock().unwrap();
        if *ended || sid <= 0 {
            return;
        }
        *ended = true;
        let members: Vec<_> = super::session_pids(sid)
            .into_iter()
            .filter_map(|pid| Member::read(pid, sid))
            .collect();
        if members.is_empty() {
            return;
        }
        for member in &members {
            member.signal(libc::SIGHUP);
            member.signal(libc::SIGCONT);
        }
        let deadline = std::time::Instant::now() + Duration::from_millis(75);
        loop {
            let alive: Vec<_> = super::session_pids(sid)
                .into_iter()
                .filter_map(|pid| Member::read(pid, sid))
                .collect();
            if alive.is_empty() {
                return;
            }
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                for member in alive {
                    member.signal(libc::SIGKILL);
                }
                return;
            }
            std::thread::sleep(left.min(Duration::from_millis(5)));
        }
    }
}

#[derive(PartialEq, Eq)]
struct Member {
    pid: libc::pid_t,
    sid: libc::pid_t,
    start: u64,
}

impl Member {
    #[cfg(target_os = "linux")]
    fn read(pid: libc::pid_t, sid: libc::pid_t) -> Option<Self> {
        let stat = std::fs::read(format!("/proc/{pid}/stat")).ok()?;
        Self::from_stat(pid, sid, &stat)
    }

    #[cfg(target_os = "linux")]
    fn from_stat(pid: libc::pid_t, sid: libc::pid_t, stat: &[u8]) -> Option<Self> {
        let fields = stat.rsplit(|&b| b == b')').next()?;
        let mut fields = std::str::from_utf8(fields).ok()?.split_ascii_whitespace();
        if matches!(fields.next()?, "Z" | "X") || fields.nth(2)?.parse::<libc::pid_t>().ok()? != sid
        {
            return None;
        }
        let start = fields.nth(15)?.parse().ok()?;
        Some(Self { pid, sid, start })
    }

    #[cfg(target_os = "macos")]
    fn read(pid: libc::pid_t, sid: libc::pid_t) -> Option<Self> {
        let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        // SAFETY: the buffer is writable for size bytes, and checked before use.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if written != size || unsafe { libc::getsid(pid) } != sid {
            return None;
        }
        // SAFETY: a full proc_bsdinfo was returned.
        let info = unsafe { info.assume_init() };
        if info.pbi_status == libc::SZOMB {
            return None;
        }
        let start = info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec;
        Some(Self { pid, sid, start })
    }

    fn signal(&self, signal: libc::c_int) {
        #[cfg(target_os = "linux")]
        let fd = {
            use std::os::fd::FromRawFd as _;

            // SAFETY: a successful pidfd_open returns a new descriptor.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, self.pid, 0) };
            (fd >= 0).then(|| unsafe { std::os::fd::OwnedFd::from_raw_fd(fd as i32) })
        };
        if Self::read(self.pid, self.sid).as_ref() != Some(self) {
            return;
        }
        #[cfg(target_os = "linux")]
        if let Some(fd) = fd {
            use std::os::fd::AsRawFd as _;

            // SAFETY: fd pins the process identity until this call completes.
            unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    signal,
                    std::ptr::null::<libc::siginfo_t>(),
                    0,
                )
            };
            return;
        }
        // SAFETY: the PID and start time were checked against the still-reserved session.
        unsafe { libc::kill(self.pid, signal) };
    }
}

#[cfg(test)]
mod tests {
    use crate::os::Session;
    use crate::proc::pty::{self, CommandBuilder, PtySize};

    #[cfg(target_os = "linux")]
    #[test]
    fn shutdown_identifies_a_member_with_a_non_utf8_process_name() {
        let mut stat = b"18 (name ) \xff) S 1 18 7".to_vec();
        for _ in 0..15 {
            stat.extend_from_slice(b" 0");
        }
        stat.extend_from_slice(b" 42");
        let member = super::Member::from_stat(18, 7, &stat).unwrap();
        assert_eq!((member.pid, member.sid, member.start), (18, 7, 42));
        assert!(super::Member::from_stat(18, 8, &stat).is_none());
    }

    #[test]
    fn shutdown_resumes_a_stopped_shell_to_run_its_hangup_trap() {
        let dir = tempfile::tempdir().unwrap();
        let mut command = CommandBuilder::new("/bin/sh");
        command.cwd(dir.path());
        command.args([
            "-c",
            "trap 'printf hung-up > result; exit 0' HUP; kill -STOP $$; while :; do :; done",
        ]);
        let mut run = pty::spawn(command, PtySize::default()).unwrap();
        let pid = run.child.process_id().unwrap();
        let mut status = 0;
        // SAFETY: the status pointer is writable and this is the test's own child.
        assert_eq!(
            unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WUNTRACED) },
            pid as libc::pid_t
        );
        assert!(libc::WIFSTOPPED(status));
        let session = Session::new(pid);
        session.terminate();
        session.before_reap();
        assert!(run.child.wait().unwrap().success());
        assert_eq!(
            std::fs::read(dir.path().join("result")).unwrap(),
            b"hung-up"
        );
    }
}
