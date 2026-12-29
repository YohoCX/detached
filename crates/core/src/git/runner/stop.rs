//! How a git call is stopped: a write is only asked, except on Windows, where it cannot be.

use std::process::Child;
use std::thread;
use std::time::{Duration, Instant};

use super::{Kind, TICK};
use crate::error::Error;
use crate::os::{self, ProcessTree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopAction {
    ForceKill,
    GracefulThenForce,
    PoliteWait,
}

pub(super) fn stop_action(kind: Kind) -> StopAction {
    match kind {
        Kind::Read => StopAction::ForceKill,
        Kind::Network => StopAction::GracefulThenForce,
        Kind::Write => StopAction::PoliteWait,
    }
}

pub(super) fn write_stop_reason(
    cancelled: bool,
    stopped: bool,
    timed_out: bool,
) -> Option<&'static str> {
    if cancelled || stopped {
        Some("was cancelled")
    } else if timed_out {
        Some("timed out")
    } else {
        None
    }
}

pub(super) fn start_write_stop(
    group: u32,
    progress: Option<&(dyn Fn(&str) + Sync)>,
) -> Vec<ProcessTree> {
    if let Some(progress) = progress {
        progress("stopping");
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let children = ProcessTree::new(group)
        .map(|root| root.descendants().collect())
        .unwrap_or_default();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let children = Vec::new();
    os::kill(group, true);
    children
}

pub(super) fn say_unresolved(progress: Option<&(dyn Fn(&str) + Sync)>) {
    if let Some(progress) = progress {
        progress(
            "Git has not stopped. The write outcome is unresolved and the repository remains locked.",
        );
    }
}

/// `ended`: Git was ended by force, as only Windows does, where it cannot be asked.
pub(super) fn uncertain(reason: &str, ended: bool) -> Error {
    let lock = match ended {
        true => " Git was ended by force: if it says that index.lock exists, delete that file.",
        false => "",
    };
    Error::Other(format!(
        "The Git write {reason}. The outcome is uncertain. Check the repository before retrying.{lock}"
    ))
}

/// SIGTERM lets git remove its lock files; SIGKILL then takes whatever is left in the group.
pub(super) fn stop(group: u32, child: &mut Child) {
    os::kill(group, true);
    let grace = if cfg!(windows) { 0 } else { 5 };
    let until = Instant::now() + Duration::from_secs(grace);
    while child.try_wait().ok().flatten().is_none() && Instant::now() < until {
        thread::sleep(TICK);
    }
    os::kill(group, false);
    let _ = child.wait();
}
