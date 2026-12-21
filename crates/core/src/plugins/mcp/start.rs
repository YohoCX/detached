use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::{Server, Slot, TICK, backoff_delay};
use crate::backend;
use crate::error::{Error, Result};
use crate::plugins::format_argv;
use crate::plugins::run::StartSpec;
use crate::proc::StderrSink;
use crate::state::Cancel;

#[derive(Clone)]
pub(super) enum Outcome {
    Ready(Arc<Server>),
    Cancelled,
    Failed(String),
}

impl Outcome {
    fn into_result(self) -> Result<Arc<Server>> {
        match self {
            Self::Ready(srv) => Ok(srv),
            Self::Cancelled => Err(Error::Cancelled),
            Self::Failed(msg) => Err(Error::Other(msg)),
        }
    }
}

/// A shared in-flight server start; cancelled only by slot stop or hash change, never one caller.
pub(super) struct InFlight {
    pub(super) hash: String,
    pub(super) stop: Cancel,
    outcome: Mutex<Option<Outcome>>,
    done: Condvar,
}

impl InFlight {
    pub(super) fn new(hash: String) -> Arc<Self> {
        Arc::new(Self {
            hash,
            stop: Cancel::default(),
            outcome: Mutex::new(None),
            done: Condvar::new(),
        })
    }

    pub(super) fn cancel(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.done.notify_all();
    }

    pub(super) fn finish(&self, outcome: Outcome) {
        *self.outcome.lock().unwrap() = Some(outcome);
        self.done.notify_all();
    }

    pub(super) fn wait(&self, deadline: Instant, cancel: &Cancel) -> Result<Arc<Server>> {
        let mut guard = self.outcome.lock().unwrap();
        loop {
            if let Some(outcome) = guard.as_ref() {
                return outcome.clone().into_result();
            }
            if self.stop.load(Ordering::SeqCst) || cancel.load(Ordering::SeqCst) {
                return Err(Error::Cancelled);
            }
            if backend::call_ended() {
                return Err(Error::Other(
                    "The agent exited before the call finished".into(),
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Error::Other("MCP server timed out while starting".into()));
            }
            let (next, _) = self.done.wait_timeout(guard, left.min(TICK)).unwrap();
            guard = next;
        }
    }
}

pub(super) struct StartJob {
    pub(super) slot: Arc<Mutex<Slot>>,
    pub(super) in_flight: Arc<InFlight>,
    pub(super) generation: u64,
    pub(super) spec: StartSpec,
    pub(super) sink: StderrSink,
    pub(super) err_sink: StderrSink,
    pub(super) handshake: bool,
    pub(super) timeout: Duration,
    pub(super) backoff_base: Duration,
    pub(super) label: &'static str,
}

fn write_log(sink: &mut StderrSink, raw: &str, redact: &[String]) {
    let ts = crate::utc::format_hms(crate::os::now());
    let clean = crate::processes::redact_str(raw, redact).replace(['\r', '\n'], " ");
    sink(format!("[{ts}] {clean}\n").as_bytes());
}

impl StartJob {
    pub(super) fn spawn(self) {
        let slot = self.slot.clone();
        let in_flight = self.in_flight.clone();
        let spawned = thread::Builder::new()
            .name("plugin-mcp-start".into())
            .spawn(move || self.run());
        if let Err(e) = spawned {
            let mut s = slot.lock().unwrap();
            if s.starting
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &in_flight))
            {
                s.starting = None;
            }
            drop(s);
            in_flight.finish(Outcome::Failed(format!(
                "Failed to spawn MCP start thread: {e}"
            )));
        }
    }

    fn run(mut self) {
        let deadline = Instant::now() + self.timeout;
        let redact = self.spec.redact().to_vec();
        let started = self
            .spec
            .resolve(&self.in_flight.stop)
            .and_then(|(proc_spec, redact)| {
                let argv = format_argv(&proc_spec.program, &proc_spec.args);
                write_log(
                    &mut self.err_sink,
                    &format!("{} start {argv}", self.label),
                    &redact,
                );
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(Error::Other("MCP server timed out before starting".into()));
                }
                Server::start(
                    &proc_spec,
                    self.sink,
                    redact,
                    self.handshake,
                    left,
                    &Cancel::default(),
                    &self.in_flight.stop,
                )
            });
        if let Err(e) = &started
            && !matches!(e, Error::Cancelled)
        {
            write_log(
                &mut self.err_sink,
                &format!("{} start error: {e}", self.label),
                &redact,
            );
        }
        let mut stale = None;
        let outcome = {
            let mut s = self.slot.lock().unwrap();
            if s.starting
                .as_ref()
                .is_some_and(|cur| Arc::ptr_eq(cur, &self.in_flight))
            {
                s.starting = None;
            }
            if s.generation != self.generation || self.in_flight.stop.load(Ordering::SeqCst) {
                stale = started.ok();
                Outcome::Cancelled
            } else {
                match started {
                    Ok(srv) => {
                        let srv = Arc::new(srv);
                        s.server = Some(srv.clone());
                        s.hash = self.in_flight.hash.clone();
                        s.cached_tools = None;
                        Outcome::Ready(srv)
                    }
                    Err(Error::Cancelled) => Outcome::Cancelled,
                    Err(e) => {
                        s.crashes = s.crashes.saturating_add(1);
                        s.backoff_until =
                            Some(Instant::now() + backoff_delay(self.backoff_base, s.crashes));
                        Outcome::Failed(e.to_string())
                    }
                }
            }
        };
        drop(stale);
        self.in_flight.finish(outcome);
    }
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::thread;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use crate::error::Error;
    use crate::git::testutil::Sandbox;
    use crate::plugins::mcp::{call_tool, list_tools, log_path, test as mcp_test};
    use crate::plugins::{Scope, accept, install, list, set_on};
    use crate::state::Cancel;

    #[test]
    fn slow_initialize_past_request_timeout_starts_once_and_is_shared_across_callers() {
        let sb = Sandbox::new();
        let bin = sb.path("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{EXE_SUFFIX}")),
        )
        .unwrap();
        sb.state.env.write().unwrap().path = bin.display().to_string();

        let gate = sb.path("init.gate");
        let src = sb.path("src").join("slow-init");
        fs::create_dir_all(&src).unwrap();
        fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"slow-init\"\nname = \"Slow Init\"\n\
                 [mcp]\nrun = [\"fake-mcp\", \"--init-gate={}\"]\n",
                gate.display().to_string().replace('\\', "\\\\")
            ),
        )
        .unwrap();
        let p = install(&sb.state, &src, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        accept(&sb.state, &p).unwrap();
        let p = list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|x| x.manifest.id == "slow-init")
            .unwrap();

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        state.plugin_mcp.set_timeout(Duration::from_millis(80));
        state.plugin_mcp.set_start_timeout(Duration::from_secs(10));
        let log = log_path(&state, &p.scope, &p.manifest.id);

        // Caller 1 starts the server via list_tools.
        let (s1, p1) = (state.clone(), p.clone());
        let h1 = thread::spawn(move || list_tools(&s1, &p1, &Cancel::default()));

        let read_pid = || {
            let text = fs::read_to_string(&log).ok()?;
            text.split("init-waiting pid=")
                .nth(1)?
                .split_once('\n')?
                .0
                .trim()
                .parse::<u32>()
                .ok()
        };
        crate::testutil::eventually("fake_mcp waiting in initialize", || read_pid().is_some());
        let pid = read_pid().unwrap();

        // Wait past the 80 ms request timeout; initialize must keep running unkilled.
        let waited = Instant::now();
        crate::testutil::eventually("past request timeout", || {
            waited.elapsed() >= Duration::from_millis(180)
        });
        assert!(
            crate::testutil::alive(pid),
            "server must stay alive past request timeout during initialize"
        );

        // Concurrent Test and call_tool share the in-flight start; a cancelled caller must not kill it.
        let (s2, p2) = (state.clone(), p.clone());
        let h2 = thread::spawn(move || mcp_test(&s2, &p2, &Cancel::default()));
        let (s3, p3) = (state.clone(), p.clone());
        let h3 = thread::spawn(move || {
            call_tool(
                &s3,
                &p3,
                "read_item",
                json!({"key": "pid"}),
                &Cancel::default(),
            )
        });
        let cancel4 = Cancel::default();
        let (s4, p4, c4) = (state.clone(), p.clone(), cancel4.clone());
        let h4 = thread::spawn(move || list_tools(&s4, &p4, &c4));
        cancel4.store(true, Ordering::SeqCst);
        assert!(matches!(h4.join().unwrap(), Err(Error::Cancelled)));
        assert!(
            crate::testutil::alive(pid),
            "cancelling one waiter must not kill shared in-flight start"
        );

        // Release initialize; all active callers succeed on the single process.
        fs::write(&gate, "go").unwrap();
        let listed = h1.join().unwrap().unwrap();
        assert_eq!(listed.len(), 2);
        let tested = h2.join().unwrap().unwrap();
        assert_eq!(tested.len(), 2);
        let called = h3.join().unwrap().unwrap();
        assert_eq!(called["content"][0]["text"], pid.to_string());

        let log_text = fs::read_to_string(&log).unwrap();
        assert_eq!(
            log_text.matches("fake_mcp ready").count(),
            1,
            "server should start once, never restarted:\n{log_text}"
        );

        // Later requests still honor the short request timeout.
        let timed_out = call_tool(
            &state,
            &p,
            "read_item",
            json!({"key": "hang"}),
            &Cancel::default(),
        );
        assert!(
            timed_out.unwrap_err().to_string().contains("timed out"),
            "subsequent request should keep request timeout"
        );
        state.stop_plugin_mcp();
    }

    #[test]
    fn cancelling_caller_during_binary_download_detaches_without_stopping_shared_start() {
        use crate::plugins::catalog::testutil::Fixture;

        let sb = Sandbox::new();
        let f = Fixture::new();
        let bytes = fs::read(crate::testutil::fake_mcp()).unwrap();
        let bin = f.serve_binary("/bin/fake-mcp", &bytes);
        let (dl_started, release_dl) = f.server.hold_path_notified("/bin/fake-mcp");

        let src = sb.path("src").join("bin-dl");
        fs::create_dir_all(&src).unwrap();
        let plat = crate::update::platform();
        fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"bin-dl\"\nname = \"Bin DL\"\n\
                 [mcp]\nrun = [\"{{binary}}\"]\n\
                 [mcp.binary.{plat}]\nurl = {:?}\nsha256 = {:?}\nsize = {}\n",
                bin.url, bin.sha256, bin.size
            ),
        )
        .unwrap();
        let p = install(&sb.state, &src, &Scope::Global).unwrap();
        set_on(&sb.state, &p, true).unwrap();
        accept(&sb.state, &p).unwrap();
        let p = list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|x| x.manifest.id == "bin-dl")
            .unwrap();

        let Sandbox { dir: _dir, state } = sb;
        let state = Arc::new(state);
        state.plugin_mcp.set_start_timeout(Duration::from_secs(10));

        // Caller 1 initiates the start and cancels while the HTTP binary download is held.
        let cancel1 = Cancel::default();
        let (s1, p1, c1) = (state.clone(), p.clone(), cancel1.clone());
        let h1 = thread::spawn(move || list_tools(&s1, &p1, &c1));
        dl_started.recv_timeout(Duration::from_secs(5)).unwrap();
        cancel1.store(true, Ordering::SeqCst);
        assert!(matches!(h1.join().unwrap(), Err(Error::Cancelled)));

        // Caller 2 joins the shared in-flight start and succeeds once the download finishes.
        let (s2, p2) = (state.clone(), p.clone());
        let h2 = thread::spawn(move || list_tools(&s2, &p2, &Cancel::default()));
        drop(release_dl);
        let listed = h2.join().unwrap().unwrap();
        assert_eq!(listed.len(), 2);
        state.stop_plugin_mcp();
    }
}
