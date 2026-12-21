use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::time::Duration;

use crate::os::ProcessTree;

const BATCH: usize = 64;

#[derive(Default)]
pub(super) struct Ready {
    pub(super) control: bool,
    pub(super) sigchld: bool,
    pub(super) eof: bool,
}

pub(super) struct Tracker {
    kq: OwnedFd,
    root: ProcessTree,
    control: Option<RawFd>,
    sig: RawFd,
    eof: Option<io::PipeReader>,
    tracked: HashMap<u32, ProcessTree>,
}

impl Tracker {
    pub(super) fn new(
        root: ProcessTree,
        control: RawFd,
        sig: RawFd,
        eof: io::PipeReader,
    ) -> io::Result<Self> {
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let kq = unsafe { OwnedFd::from_raw_fd(fd) };
        if unsafe { libc::fcntl(kq.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let eof_fd = eof.as_raw_fd();
        let tracker = Self {
            kq,
            root,
            control: Some(control),
            sig,
            eof: Some(eof),
            tracked: HashMap::new(),
        };
        tracker.add_read(control)?;
        tracker.add_read(sig)?;
        tracker.add_read(eof_fd)?;
        Ok(tracker)
    }

    pub(super) fn drop_control(&mut self) {
        if let Some(fd) = self.control.take() {
            let _ = self.del_read(fd);
        }
    }

    pub(super) fn drop_eof(&mut self) {
        if let Some(eof) = self.eof.take() {
            let _ = self.del_read(eof.as_raw_fd());
        }
    }

    pub(super) fn watch(&mut self, pid: u32) {
        let mut seen = HashSet::new();
        self.watch_tree(pid, self.root.started, None, &mut seen);
    }

    pub(super) fn scan_all(&mut self) {
        self.tracked.retain(|_, id| id.alive());
        let mut seen = HashSet::new();
        let seeds: Vec<ProcessTree> = std::iter::once(self.root)
            .chain(self.tracked.values().copied())
            .collect();
        for parent in seeds {
            for child in crate::os::child_pids(parent.pid) {
                self.watch_tree(child, parent.started, None, &mut seen);
            }
        }
        let sid = self.root.pid as libc::pid_t;
        for pid in crate::os::session_pids(sid) {
            if pid > 0 {
                self.watch_tree(pid as u32, self.root.started, Some(sid), &mut seen);
            }
        }
    }

    pub(super) fn owned(&mut self) -> Vec<ProcessTree> {
        self.scan_all();
        self.tracked.values().copied().collect()
    }

    pub(super) fn wait(&mut self, timeout: Duration) -> Ready {
        let mut ready = Ready::default();
        let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; BATCH];
        let ts = libc::timespec {
            tv_sec: timeout.as_secs() as libc::time_t,
            tv_nsec: timeout.subsec_nanos() as libc::c_long,
        };
        let n = unsafe {
            libc::kevent(
                self.kq.as_raw_fd(),
                std::ptr::null(),
                0,
                events.as_mut_ptr(),
                BATCH as libc::c_int,
                &raw const ts,
            )
        };
        if n > 0 {
            for ev in &events[..n as usize] {
                self.handle_event(ev, &mut ready);
            }
        }
        ready
    }

    fn handle_event(&mut self, ev: &libc::kevent, ready: &mut Ready) {
        if ev.flags & libc::EV_ERROR != 0 {
            return;
        }
        match ev.filter {
            libc::EVFILT_READ => {
                let fd = ev.ident as RawFd;
                if self.control == Some(fd) {
                    ready.control = true;
                } else if fd == self.sig {
                    ready.sigchld = true;
                } else if self.eof.as_ref().is_some_and(|e| e.as_raw_fd() == fd) {
                    ready.eof = true;
                }
            }
            libc::EVFILT_PROC => {
                let pid = ev.ident as u32;
                if let Some(&parent) = self.tracked.get(&pid) {
                    if parent.alive() {
                        let mut seen = HashSet::new();
                        for child in crate::os::child_pids(pid) {
                            self.watch_tree(child, parent.started, None, &mut seen);
                        }
                    } else if ev.fflags & libc::NOTE_EXIT != 0 {
                        self.tracked.remove(&pid);
                    }
                }
            }
            _ => {}
        }
    }

    fn watch_tree(
        &mut self,
        pid: u32,
        min_started: u64,
        session: Option<libc::pid_t>,
        seen: &mut HashSet<u32>,
    ) {
        if pid == self.root.pid || seen.contains(&pid) {
            return;
        }
        let Some(id) = ProcessTree::new(pid) else {
            return;
        };
        if id.started < min_started
            || session.is_some_and(|sid| unsafe { libc::getsid(pid as libc::pid_t) } != sid)
        {
            return;
        }
        seen.insert(pid);
        if self.tracked.get(&pid) == Some(&id) {
            for child in crate::os::child_pids(pid) {
                self.watch_tree(child, id.started, None, seen);
            }
            return;
        }
        // Register before scanning children so forks during the scan are queued in kqueue.
        let ev = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_CLEAR | libc::EV_RECEIPT,
            fflags: libc::NOTE_FORK | libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        if !self.apply(ev).is_ok_and(|err| err == 0) {
            return;
        }
        if ProcessTree::new(pid) != Some(id) {
            let del = libc::kevent {
                ident: pid as usize,
                filter: libc::EVFILT_PROC,
                flags: libc::EV_DELETE | libc::EV_RECEIPT,
                fflags: 0,
                data: 0,
                udata: std::ptr::null_mut(),
            };
            let _ = self.apply(del);
            return;
        }
        self.tracked.insert(pid, id);
        for child in crate::os::child_pids(pid) {
            self.watch_tree(child, id.started, None, seen);
        }
    }

    fn add_read(&self, fd: RawFd) -> io::Result<()> {
        let ev = libc::kevent {
            ident: fd as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        match self.apply(ev)? {
            0 => Ok(()),
            err => Err(io::Error::from_raw_os_error(err)),
        }
    }

    fn del_read(&self, fd: RawFd) -> io::Result<()> {
        let ev = libc::kevent {
            ident: fd as usize,
            filter: libc::EVFILT_READ,
            flags: libc::EV_DELETE | libc::EV_RECEIPT,
            fflags: 0,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let _ = self.apply(ev)?;
        Ok(())
    }

    fn apply(&self, change: libc::kevent) -> io::Result<i32> {
        let mut receipt: libc::kevent = unsafe { std::mem::zeroed() };
        let zero = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        loop {
            let n = unsafe {
                libc::kevent(
                    self.kq.as_raw_fd(),
                    &raw const change,
                    1,
                    &raw mut receipt,
                    1,
                    &raw const zero,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            return Ok(if n > 0 && receipt.flags & libc::EV_ERROR != 0 {
                receipt.data as i32
            } else {
                0
            });
        }
    }
}
