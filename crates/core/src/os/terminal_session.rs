use std::io;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Hangs up on all of `sid`; the members that got it.
fn hang_up(sid: libc::pid_t) -> usize {
    let members = members(sid);
    for member in &members {
        member.signal(libc::SIGHUP);
        member.signal(libc::SIGCONT);
    }
    members.len()
}

fn members(sid: libc::pid_t) -> Vec<Member> {
    let pids = super::session_pids(sid).into_iter();
    pids.filter_map(|pid| Member::read(pid, sid)).collect()
}

impl super::Session {
    /// Asks all of it to end, or ends it. What called `setsid` has left it.
    pub(crate) fn signal(&self, term: bool) {
        super::kill(self.sid as u32, term);
        let signal = if term { libc::SIGTERM } else { libc::SIGKILL };
        let strays = members(self.sid).into_iter();
        // SAFETY: only reads the group of a pid.
        for member in strays.filter(|m| unsafe { libc::getpgid(m.pid) } != self.sid) {
            member.signal(signal);
        }
    }

    pub(crate) fn alive(&self) -> bool {
        // SAFETY: signal 0 only checks that the group has a process.
        unsafe { libc::killpg(self.sid, 0) == 0 || !members(self.sid).is_empty() }
    }
}

#[derive(Default)]
pub(super) struct Shutdown(Mutex<bool>);

impl Shutdown {
    /// The shell has ended by itself: what was told to outlive it goes on.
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
                if !std::mem::replace(&mut *self.0.lock().unwrap(), true) {
                    hang_up(sid);
                }
                return;
            }
            if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                *self.0.lock().unwrap() = true;
                return;
            }
        }
    }

    /// Hangs up, and ends after `grace` what still lives.
    pub(super) fn terminate(&self, sid: libc::pid_t, grace: Duration) {
        let mut ended = self.0.lock().unwrap();
        if *ended || sid <= 0 {
            return;
        }
        *ended = true;
        if hang_up(sid) == 0 {
            return;
        }
        let deadline = Instant::now() + grace;
        let mut pause = Duration::from_millis(5);
        loop {
            let alive = members(sid);
            if alive.is_empty() {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                for member in alive {
                    member.signal(libc::SIGKILL);
                }
                return;
            }
            std::thread::sleep(left.min(pause));
            pause = (pause * 2).min(Duration::from_millis(100));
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
        super::process::signal_verified(self.pid, signal, || {
            Self::read(self.pid, self.sid).as_ref() == Some(self)
        });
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
        session.terminate(crate::proc::GRACE);
        session.before_reap();
        assert!(run.child.wait().unwrap().success());
        assert_eq!(
            std::fs::read(dir.path().join("result")).unwrap(),
            b"hung-up"
        );
    }

    /// A shell in `dir` that runs `script`, once it has written a line; the line. All else it
    /// writes is read too: macOS keeps a program that exits until its terminal is empty.
    fn shell(
        dir: &std::path::Path,
        script: &str,
    ) -> (pty::Pty, Box<dyn pty::Child + Send + Sync>, Session, String) {
        use std::io::{BufRead, BufReader};
        let mut command = CommandBuilder::new("/bin/sh");
        command.cwd(dir);
        command.args(["-c", script]);
        let run = pty::spawn(command, PtySize::default()).unwrap();
        let mut reader = BufReader::new(run.reader);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        std::thread::spawn(move || std::io::copy(&mut reader, &mut std::io::sink()));
        let session = Session::new(run.child.process_id().unwrap());
        (run.pty, run.child, session, line.trim().into())
    }

    #[test]
    fn a_program_whose_terminal_closes_has_time_to_end_its_work() {
        let dir = tempfile::tempdir().unwrap();
        let script = "trap 'sleep 0.4; printf saved > result; exit 0' HUP; \
            sleep 60 & echo ready; wait; sleep 60";
        let (_pty, mut child, session, _) = shell(dir.path(), script);
        session.terminate(crate::proc::GRACE);
        crate::testutil::eventually("the shell ends", || child.try_wait().unwrap().is_some());
        let saved = std::fs::read_to_string(dir.path().join("result"));
        assert_eq!(saved.unwrap(), "saved");
    }

    #[test]
    fn what_was_told_to_outlive_its_shell_goes_on_after_exit() {
        let dir = tempfile::tempdir().unwrap();
        let script = "(trap '' HUP; touch ready; exec sleep 60) >/dev/null 2>&1 & \
            until [ -e ready ]; do :; done; echo $!";
        let (_pty, mut child, session, pid) = shell(dir.path(), script);
        let pid = pid.parse().unwrap();
        session.before_reap();
        crate::testutil::eventually("the shell ends", || child.try_wait().unwrap().is_some());
        assert!(crate::testutil::alive(pid));
        // SAFETY: the test's own process.
        unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
    }
}
