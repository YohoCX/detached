use std::fs::{self, OpenOptions};
use std::io;
use std::os::fd::IntoRawFd;
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering};

static MARKER: AtomicI32 = AtomicI32::new(-1);

pub fn install(config_dir: &Path) -> io::Result<()> {
    let dir = config_dir.join("crashes");
    fs::create_dir_all(&dir)?;
    let marker = dir.join("native-pending");
    let file = OpenOptions::new().create(true).append(true).open(&marker)?;
    recover(&dir, &fs::read(marker)?)?;
    file.set_len(0)?;
    MARKER.store(file.into_raw_fd(), Ordering::Relaxed);
    for sig in [
        libc::SIGABRT,
        libc::SIGBUS,
        libc::SIGFPE,
        libc::SIGILL,
        libc::SIGSEGV,
        libc::SIGTRAP,
    ] {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = mark as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_ONSTACK;
        unsafe {
            libc::sigemptyset(&mut action.sa_mask);
            if libc::sigaction(sig, &action, std::ptr::null_mut()) != 0 {
                return Err(io::Error::last_os_error());
            }
        }
    }
    Ok(())
}

extern "C" fn mark(signal: libc::c_int) {
    // Only async-signal-safe calls are allowed here.
    unsafe {
        let record = [libc::getpid(), signal];
        libc::write(
            MARKER.load(Ordering::Relaxed),
            record.as_ptr().cast(),
            size_of_val(&record),
        );
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
}

fn recover(dir: &Path, bytes: &[u8]) -> io::Result<()> {
    let Some(record) = bytes.as_chunks::<8>().0.last() else {
        return Ok(());
    };
    let pid = i32::from_ne_bytes(record[..4].try_into().unwrap());
    let signal = i32::from_ne_bytes(record[4..].try_into().unwrap());
    #[cfg(target_os = "linux")]
    let details = format!("If systemd-coredump saved the crash, run coredumpctl info {pid}.");
    #[cfg(target_os = "macos")]
    let details = "Look for Detached in Console › Crash Reports.";
    super::write(
        dir,
        &format!("Detached crashed with signal {signal} (PID {pid}).\n{details}\n"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pending_native_crash_identifies_the_system_report() {
        let dir = tempfile::tempdir().unwrap();
        recover(dir.path(), &[0]).unwrap();
        assert!(super::super::reports(dir.path()).unwrap().is_empty());
        let record = [4321_i32.to_ne_bytes(), libc::SIGSEGV.to_ne_bytes()].concat();
        recover(dir.path(), &record).unwrap();
        let file = super::super::reports(dir.path()).unwrap().pop().unwrap();
        let report = fs::read_to_string(file).unwrap();
        assert!(report.contains(&format!("signal {} (PID 4321)", libc::SIGSEGV)));
        #[cfg(target_os = "linux")]
        assert!(report.contains("coredumpctl info 4321"));
        #[cfg(target_os = "macos")]
        assert!(report.contains("Console › Crash Reports"));
    }
}
