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
        if signal != libc::SIGABRT || !super::ABORTING.load(Ordering::SeqCst) {
            let record = [libc::getpid(), signal];
            libc::write(
                MARKER.load(Ordering::Relaxed),
                record.as_ptr().cast(),
                size_of_val(&record),
            );
        }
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

    #[test]
    fn abort_after_panic_keeps_the_panic_report_while_a_real_sigabrt_is_still_recorded() {
        const MODE: &str = "DETACHED_CRASH_TEST_MODE";
        const DIR: &str = "DETACHED_CRASH_TEST_DIR";
        if let (Some(mode), Some(dir)) = (std::env::var_os(MODE), std::env::var_os(DIR)) {
            let zero = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            unsafe { libc::setrlimit(libc::RLIMIT_CORE, &zero) };
            let dir = std::path::PathBuf::from(dir);
            let save_dir = dir.clone();
            std::panic::set_hook(Box::new(move |info| super::super::save(&save_dir, info)));
            install(&dir).unwrap();
            match mode.to_string_lossy().as_ref() {
                "cannot-unwind" => {
                    fn trigger() {
                        panic!("real boom");
                    }
                    extern "C" fn boom() {
                        trigger();
                    }
                    std::hint::black_box(boom as extern "C" fn())();
                }
                "survived-then-abort" => {
                    let _ = std::thread::spawn(|| panic!("survived")).join();
                    unsafe { libc::abort() };
                }
                other => panic!("unknown mode {other}"),
            }
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let test = std::thread::current().name().unwrap().to_owned();
        for (mode, want_panic) in [("cannot-unwind", true), ("survived-then-abort", false)] {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(&exe)
                .args(["--exact", &test])
                .env(MODE, mode)
                .env(DIR, dir.path())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(!status.success(), "{mode} should abort");
            let crashes = dir.path().join("crashes");
            let pending = fs::read(crashes.join("native-pending")).unwrap();
            recover(&crashes, &pending).unwrap();
            let newest = super::super::newest(dir.path()).unwrap();
            let text = fs::read_to_string(newest).unwrap();
            if want_panic {
                assert!(pending.is_empty(), "{mode} wrote native-pending");
                assert!(text.contains("panic: real boom\n"), "{mode}: {text}");
                assert!(!text.contains("crashed with signal"), "{mode}: {text}");
            } else {
                assert!(!pending.is_empty(), "{mode} missed native-pending");
                assert!(
                    text.contains(&format!("signal {}", libc::SIGABRT)),
                    "{mode}: {text}"
                );
            }
        }
    }
}
