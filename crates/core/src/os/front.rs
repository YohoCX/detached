//! What runs in a terminal in front of its shell and behind it, and where the shell is.

use std::path::PathBuf;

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

    /// The name of a job of the shell that is paused or runs in the background. What a prompt
    /// keeps for itself does not read the terminal.
    pub fn job(&self) -> Option<String> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            let front = terminal_group(self.sid);
            let mut children = children(self.sid).into_iter();
            name(children.find(|&pid| {
                // SAFETY: only reads the group of a pid.
                let group = unsafe { libc::getpgid(pid) };
                group > 0 && group != self.sid && Some(group) != front && reads_terminal(pid)
            })?)
        }
        #[cfg(windows)]
        None
    }

    /// The folder the shell is in now, where the system tells it.
    pub fn cwd(&self) -> Option<PathBuf> {
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        return cwd(self.sid);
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

#[cfg(target_os = "linux")]
fn cwd(pid: libc::pid_t) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
fn cwd(pid: libc::pid_t) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;

    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as libc::c_int;
    let at = (&raw mut info).cast();
    // SAFETY: the buffer is as long as told.
    let got = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, at, size) };
    let path = info.pvi_cdir.vip_path.as_flattened();
    // SAFETY: the system ends the path with a zero, and the buffer began as zeros.
    let path = unsafe { std::ffi::CStr::from_ptr(path.as_ptr()) };
    (got == size).then(|| std::ffi::OsStr::from_bytes(path.to_bytes()).into())
}

#[cfg(target_os = "linux")]
fn children(pid: libc::pid_t) -> Vec<libc::pid_t> {
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"));
    let children = children.unwrap_or_default();
    let pids = children.split_whitespace();
    pids.filter_map(|pid| pid.parse().ok()).collect()
}

#[cfg(target_os = "macos")]
fn children(pid: libc::pid_t) -> Vec<libc::pid_t> {
    let children = super::process::child_pids(pid as u32).into_iter();
    children.map(|pid| pid as libc::pid_t).collect()
}

#[cfg(target_os = "linux")]
fn reads_terminal(pid: libc::pid_t) -> bool {
    std::fs::read_link(format!("/proc/{pid}/fd/0")).is_ok_and(|of| of.starts_with("/dev/pts"))
}

#[cfg(target_os = "macos")]
fn reads_terminal(pid: libc::pid_t) -> bool {
    #[repr(C)]
    struct FdInfo {
        file: [u64; 3],
        vnode: libc::vnode_info_path,
    }
    const PROC_PIDFDVNODEPATHINFO: libc::c_int = 2;
    let mut info: FdInfo = unsafe { std::mem::zeroed() };
    let size = size_of_val(&info) as libc::c_int;
    let at = (&raw mut info).cast();
    // SAFETY: the buffer is as long as told.
    let got = unsafe { libc::proc_pidfdinfo(pid, 0, PROC_PIDFDVNODEPATHINFO, at, size) };
    let path = info.vnode.vip_path.as_flattened();
    let of = b"/dev/ttys";
    got == size && (path.iter().zip(of)).all(|(is, of)| *is as u8 == *of)
}
