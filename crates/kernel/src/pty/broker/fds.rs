//! Prevents the PTY broker from inheriting unrelated file descriptors from its caller.

#[cfg(target_os = "linux")]
use std::ffi::c_uint;
use std::ffi::{c_int, c_long};
use std::os::unix::process::CommandExt;
use std::process::Command;

const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;
const FALLBACK_MAX_FD: c_int = 65_536;

#[cfg(target_os = "linux")]
const FIRST_EXTRA_FD: c_uint = 3;
#[cfg(target_os = "linux")]
const SYS_CLOSE_RANGE: c_long = 436;
#[cfg(target_os = "linux")]
const CLOSE_RANGE_CLOEXEC: c_uint = 1 << 2;

#[cfg(target_os = "linux")]
const SC_OPEN_MAX: c_int = 4;
#[cfg(target_os = "macos")]
const SC_OPEN_MAX: c_int = 5;

unsafe extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn sysconf(name: c_int) -> c_long;
    #[cfg(target_os = "linux")]
    fn syscall(num: c_long, ...) -> c_long;
}

fn open_fd_limit() -> c_int {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let limit = unsafe { sysconf(SC_OPEN_MAX) };
        if limit > 3 {
            return limit.min(c_long::from(FALLBACK_MAX_FD)) as c_int;
        }
    }
    1024
}

/// Marks inherited descriptors `>= 3` close-on-exec so the broker keeps only stdio.
pub(super) fn cloexec_inherited(cmd: &mut Command) {
    let limit = open_fd_limit();
    // CLOEXEC keeps std's internal exec-error pipe open until exec succeeds.
    unsafe {
        cmd.pre_exec(move || {
            #[cfg(target_os = "linux")]
            if syscall(
                SYS_CLOSE_RANGE,
                FIRST_EXTRA_FD,
                c_uint::MAX,
                CLOSE_RANGE_CLOEXEC,
            ) == 0
            {
                return Ok(());
            }
            for fd in 3..limit {
                let _ = fcntl(fd, F_SETFD, FD_CLOEXEC);
            }
            Ok(())
        });
    }
}

#[cfg(test)]
pub(super) fn clear_cloexec(fd: c_int) -> std::io::Result<()> {
    if unsafe { fcntl(fd, F_SETFD, 0) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
