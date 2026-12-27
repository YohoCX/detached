//! What runs in a terminal in front of its shell.

use super::Session;

impl Session {
    /// Whether the terminal is a program's and not its shell's.
    pub fn busy(&self) -> bool {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return self.group_in_front().is_some();
        #[cfg(windows)]
        self.has_children()
    }

    /// The name of that program, where the system tells it.
    pub fn in_front(&self) -> Option<String> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return name(self.group_in_front()?);
        #[cfg(windows)]
        None
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn group_in_front(&self) -> Option<libc::pid_t> {
        terminal_group(self.sid).filter(|&group| group > 0 && group != self.sid)
    }
}

#[cfg(target_os = "macos")]
fn terminal_group(pid: libc::pid_t) -> Option<libc::pid_t> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as libc::c_int;
    let at = (&raw mut info).cast();
    // SAFETY: the buffer is as long as told.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, at, size) };
    (got == size).then_some(info.e_tpgid as libc::pid_t)
}

#[cfg(target_os = "linux")]
fn terminal_group(pid: libc::pid_t) -> Option<libc::pid_t> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name before the last bracket may hold spaces; then come state, ppid, pgrp, session, tty.
    let (_, rest) = stat.rsplit_once(')')?;
    rest.split_whitespace().nth(5)?.parse().ok()
}

#[cfg(target_os = "macos")]
fn name(pid: libc::pid_t) -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: the buffer is as long as told.
    let got = unsafe { libc::proc_name(pid, name.as_mut_ptr().cast(), name.len() as u32) };
    let name = name.get(..usize::try_from(got).ok()?)?;
    (!name.is_empty()).then(|| String::from_utf8_lossy(name).into_owned())
}

#[cfg(target_os = "linux")]
fn name(pid: libc::pid_t) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned()).filter(|name| !name.is_empty())
}
