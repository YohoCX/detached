use std::io::{self, ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicI32, Ordering};

static SIGTERM_FD: AtomicI32 = AtomicI32::new(-1);

/// Watches for `SIGTERM` through a self-pipe and restores the prior handler on drop.
pub struct Sigterm {
    reader: io::PipeReader,
    _writer: io::PipeWriter,
    prev: libc::sigaction,
}

impl Sigterm {
    pub fn watch() -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        let fd = writer.as_raw_fd();
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        if SIGTERM_FD
            .compare_exchange(-1, fd, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "SIGTERM watcher already active",
            ));
        }
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = on_sigterm as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        let mut prev: libc::sigaction = unsafe { std::mem::zeroed() };
        unsafe {
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(libc::SIGTERM, &action, &mut prev) != 0 {
                let err = io::Error::last_os_error();
                SIGTERM_FD.store(-1, Ordering::Release);
                return Err(err);
            }
        }
        Ok(Self {
            reader,
            _writer: writer,
            prev,
        })
    }

    pub fn wait(mut self) -> io::Result<()> {
        let mut buf = [0u8; 1];
        loop {
            match self.reader.read(&mut buf) {
                Ok(_) => return Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Sigterm {
    fn drop(&mut self) {
        unsafe {
            libc::sigaction(libc::SIGTERM, &self.prev, std::ptr::null_mut());
        }
        SIGTERM_FD.store(-1, Ordering::Release);
    }
}

extern "C" fn on_sigterm(_: libc::c_int) {
    let fd = SIGTERM_FD.load(Ordering::Acquire);
    if fd >= 0 {
        let b = 0u8;
        unsafe {
            let err = super::errno_ptr();
            let saved = *err;
            libc::write(fd, (&raw const b).cast(), 1);
            *err = saved;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigterm_watch_receives_signal() {
        let term = Sigterm::watch().unwrap();
        assert!(matches!(
            Sigterm::watch(),
            Err(e) if e.kind() == ErrorKind::AlreadyExists
        ));
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        term.wait().unwrap();
        Sigterm::watch().unwrap();
    }
}
