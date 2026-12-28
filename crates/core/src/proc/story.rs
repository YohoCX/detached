//! What the log file tells of an agent's process.

use std::time::{Duration, Instant};
use std::{path, thread};

use super::{Proc, Spec};
use crate::logger::{self, Level};

/// Lines of its stderr that an agent which failed leaves in the log.
const LAST: usize = 5;
/// The rest of stderr may come after the exit.
const DRAIN: Duration = Duration::from_millis(300);

pub(super) fn follow(spec: &Spec, proc: &Proc) {
    let program = path::absolute(&spec.program).unwrap_or_default();
    let name = program.file_stem().unwrap_or_default().to_string_lossy();
    let who = format!("{name}, process {}, in {}", proc.pid, spec.cwd.display());
    logger::info("agent", format!("Started {who}"));
    let (exit, stderr, start) = (proc.exit.clone(), proc.stderr.clone(), Instant::now());
    let watch = move || {
        let (lock, ended) = &*exit;
        let status = ended.wait_while(lock.lock().unwrap(), |status| status.is_none());
        let Some(status) = *status.unwrap() else {
            return;
        };
        let took = logger::took(start.elapsed());
        let mut said = format!("{who} ended after {took}, {status}");
        let failed = status.code().is_some_and(|code| code != 0);
        if failed {
            thread::sleep(DRAIN);
            let stderr = String::from_utf8_lossy(&stderr.lock().unwrap()).into_owned();
            let lines: Vec<_> = stderr.trim().lines().collect();
            let last = lines[lines.len().saturating_sub(LAST)..].join("\n");
            if !last.is_empty() {
                said = format!("{said}. It said last: {last}");
            }
        }
        let level = if failed { Level::Warn } else { Level::Info };
        logger::write(level, "agent", said);
    };
    let _ = thread::Builder::new().name("agent-end".into()).spawn(watch);
}

#[cfg(all(test, unix))]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::testutil::{eventually, logged};

    #[test]
    fn an_agent_that_fails_leaves_its_code_and_its_last_words() {
        let said = logged();
        let spec = Spec {
            program: PathBuf::from("/bin/sh"),
            args: ["-c", "echo no login for told-agent >&2; exit 3"]
                .map(Into::into)
                .into(),
            cwd: std::env::temp_dir(),
            env: crate::proc::env(&[], |k| std::env::var_os(k)),
            temporary_dir: None,
        };
        let proc = Proc::spawn_agent(&spec, None, None).unwrap();
        let started = format!("info  agent   Started sh, process {}, in ", proc.pid);
        assert!(said().contains(&started), "{}", said());
        eventually("the end was not told", || said().contains("told-agent"));
        let said = said();
        let end = said.lines().find(|l| l.contains("told-agent")).unwrap();
        assert!(end.contains(" warn  agent   sh, process "), "{end}");
        assert!(
            end.ends_with("exit status: 3. It said last: no login for told-agent"),
            "{end}"
        );
    }
}
