#[cfg(windows)]
use std::io::Write;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use super::{Lines, Output, Run, Stopper};
use crate::error::{Error, Result};
use crate::proc::pty;

const OPEN_AFTER: Duration = Duration::from_millis(500);

pub(super) fn drive(
    spawned: pty::Spawned,
    mut lines: Lines,
    out: Arc<dyn Fn(Output) + Send + Sync>,
    #[cfg(windows)] script: tempfile::TempPath,
) -> Result<Run> {
    let pty::Spawned {
        pty,
        mut reader,
        #[cfg(windows)]
        writer,
        #[cfg(not(windows))]
            writer: _,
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
    #[cfg(windows)]
    let (held, wait_pty, writer, wait_writer) = {
        let writer = Arc::new(Mutex::new(Some(writer)));
        (job.clone(), pty.clone(), writer.clone(), writer)
    };
    let (read, done) = mpsc::channel::<()>();
    let sink = out.clone();
    thread("process read", move || {
        let mut buf = [0; 8192];
        loop {
            let timeout = lines.has_pending().then_some(OPEN_AFTER);
            match reader.read_timeout(&mut buf, timeout) {
                Ok(0) => break,
                Ok(n) => {
                    // ConPTY prints nothing until told its cursor, and ends once this input closes.
                    #[cfg(windows)]
                    if buf[..n].windows(4).any(|w| w == b"\x1b[6n")
                        && let Some(w) = writer.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                    {
                        _ = w.write_all(b"\x1b[1;1R");
                    }
                    lines.feed(&buf[..n], &*sink)
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => lines.open(&*sink),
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
        given: None,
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
            match rx.recv_timeout(crate::testutil::scaled(Duration::from_secs(5))) {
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

    #[cfg(unix)]
    #[test]
    fn a_unix_run_does_not_reply_to_cursor_position_queries() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let command = "python3 -c 'import os, select, sys, termios; \
            a = termios.tcgetattr(0); a[3] &= ~termios.ICANON; \
            termios.tcsetattr(0, termios.TCSANOW, a); \
            pad = (b\"x\" * 4095 + bytes([10])) * 128; \
            sys.stdout.buffer.write(bytes([27]) + b\"[6n\" + bytes([10]) + pad); \
            sys.stdout.buffer.flush(); \
            r = os.read(0, 64) if select.select([0], [], [], 0)[0] else b\"\"; \
            print(\"reply=\" + repr(r))'";
        let def = Definition {
            name: "dsr".into(),
            command: command.into(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
        let mut got = vec![];
        loop {
            match rx.recv_timeout(crate::testutil::scaled(Duration::from_secs(10))) {
                Ok(Output::Line(l)) if !l.is_empty() && l.bytes().all(|b| b == b'x') => {}
                Ok(o) => got.push(o),
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    run.stop();
                    panic!("process hung after printing cursor query");
                }
            }
        }
        assert!(got.contains(&Output::Line("reply=b''".into())), "{got:?}");
        assert!(
            !got.iter()
                .any(|o| matches!(o, Output::Line(l) if l.contains("1;1R"))),
            "{got:?}"
        );
        assert_eq!(got.last(), Some(&Output::Exit(Some(0))));
        drop(run);
    }

    #[cfg(windows)]
    #[test]
    fn stop_ends_the_process_and_what_outlived_the_leader_on_windows() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let pid_file = sb.path("child.pid");
        let script = sb.path("daemon.ps1");
        std::fs::write(
            &script,
            format!(
                "$p = Start-Process -NoNewWindow -PassThru -FilePath powershell \
                 -ArgumentList '-NoProfile','-Command','Start-Sleep 60'\r\n\
                 $p.Id | Set-Content -LiteralPath '{}'\r\n\
                 Write-Output started\r\n",
                pid_file.display()
            ),
        )
        .unwrap();
        let def = Definition {
            name: "daemon".into(),
            command: format!(
                "powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\"",
                script.display()
            ),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel();
        let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
        let timeout = crate::testutil::scaled(Duration::from_secs(10));
        loop {
            match rx.recv_timeout(timeout).unwrap() {
                Output::Line(l) if l.trim() == "started" => break,
                Output::Line(_) | Output::Open(_) => {}
                other => panic!("unexpected output before started: {other:?}"),
            }
        }
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(crate::testutil::alive(pid));
        assert!(run.stopper.job.active());
        run.stop();
        assert!(!run.stopper.job.active());
        crate::testutil::eventually("child process stopped", || !crate::testutil::alive(pid));
        loop {
            match rx.recv_timeout(timeout).unwrap() {
                Output::Exit(_) => break,
                Output::Line(_) | Output::Open(_) | Output::Ready => {}
            }
        }
    }
}
