use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use super::{Lines, Output, Run, Stopper};
use crate::error::{Error, Result};
use crate::proc::pty;

pub(super) fn drive(
    spawned: pty::Spawned,
    mut lines: Lines,
    out: Arc<dyn Fn(Output) + Send + Sync>,
    #[cfg(windows)] script: tempfile::TempPath,
) -> Result<Run> {
    let pty::Spawned {
        pty,
        mut reader,
        writer,
        mut child,
    } = spawned;
    let pid = child.process_id().unwrap_or(0);
    #[cfg(unix)]
    if pid == 0 || pid > i32::MAX as u32 {
        let _ = child.kill();
        return Err(Error::Other("No process id.".into()));
    }
    #[cfg(windows)]
    let job = {
        let handle = child
            .as_raw_handle()
            .ok_or_else(|| Error::Other("No process".into()));
        Arc::new(crate::proc::job::Job::new(handle?)?)
    };
    let pty = Arc::new(Mutex::new(Some(pty)));
    let writer = Arc::new(Mutex::new(Some(writer)));
    #[cfg(windows)]
    let (held, wait_pty, wait_writer) = (job.clone(), pty.clone(), writer.clone());
    let (read, done) = mpsc::channel::<()>();
    let sink = out.clone();
    thread("process read", move || {
        let mut buf = [0; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    // ConPTY prints nothing until told its cursor, and ends once this input closes.
                    if buf[..n].windows(4).any(|w| w == b"\x1b[6n")
                        && let Some(w) = writer.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                    {
                        _ = w.write_all(b"\x1b[1;1R");
                    }
                    lines.feed(&buf[..n], &*sink)
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        lines.flush(&*sink);
        drop(read);
    })?;
    let ended = Arc::new((Mutex::new(false), Condvar::new()));
    let flag = ended.clone();
    thread("process wait", move || {
        let status = child.wait();
        // What it started outlives it in its group or job, which Stop still reaches meanwhile.
        #[cfg(unix)]
        // SAFETY: signal 0 only checks that the group has a process.
        let alive = || unsafe { libc::killpg(pid as i32, 0) } == 0;
        #[cfg(windows)]
        let alive = || held.active();
        while alive() {
            std::thread::sleep(Duration::from_millis(50));
        }
        #[cfg(windows)]
        {
            // Dropping ConPTY's input and master flushes output and ends the reader at once.
            let writer = wait_writer.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(writer);
            let pty = wait_pty.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(pty);
        }
        // A process outside the group may hold the PTY open: the lines already in it, then the exit.
        _ = done.recv_timeout(Duration::from_secs(1));
        let code = status.ok().filter(|s| s.signal().is_none());
        out(Output::Exit(code.map(|s| s.exit_code() as i32)));
        *flag.0.lock().unwrap() = true;
        flag.1.notify_all();
    })?;
    let stopper = Stopper {
        pid,
        ended,
        #[cfg(windows)]
        job,
    };
    Ok(Run {
        pty,
        stopper,
        #[cfg(windows)]
        _script: script,
    })
}

fn thread(name: &str, f: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new().name(name.into()).spawn(f)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::super::{Definition, Output, start};
    use crate::git::testutil::Sandbox;

    #[test]
    fn a_run_closes_its_reader_on_child_exit_before_drop_and_passes_env_verbatim() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let literal = "a&b (c) %UNEXPANDED%";
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("META_VAR".into(), literal.into()));
        let command = if cfg!(windows) {
            "set META_VAR"
        } else {
            "printf 'META_VAR=%s\\n' \"$META_VAR\""
        };
        let def = Definition {
            name: "meta".into(),
            command: command.into(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
        let mut got = vec![];
        loop {
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Output::Line(l)) if l.is_empty() => {}
                Ok(o) => got.push(o),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("reader did not close while Run was held: {got:?}")
                }
            }
        }
        assert!(
            got.contains(&Output::Line(format!("META_VAR={literal}"))),
            "{got:?}"
        );
        assert_eq!(got.last(), Some(&Output::Exit(Some(0))));
        drop(run);
    }
}
