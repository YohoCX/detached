use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use agent_client_protocol::v1::schema::{
    ContentBlock, ContentChunk, EmbeddedResource, EmbeddedResourceResource, ImageContent,
    ListSessionsRequest, PromptCapabilities, ResourceLink, SessionConfigOptionValue, SessionUpdate,
    SetSessionConfigOptionRequest, TextContent, TextResourceContents,
};
use detached_core::backend::{
    Answer, Cause, Chip, ChipKind, Config, Exit, Failure, Limit, Opened, Part, Prompt,
    Session as _, Setting, StopReason, Tool, Turn, TurnConfig,
};
use detached_core::git::testutil::Sandbox;
use detached_core::host::Call;
use detached_core::testutil::alive;
use serde_json::Value;

use super::adapter::Adapter;
use super::session::Demux;
use super::wire::{always_rule, update, uri};
use super::*;

fn wait() -> Duration {
    detached_core::testutil::scaled(Duration::from_secs(30))
}

/// `fake_acp`; a host child takes its parent's rather than running cargo again.
fn fake() -> PathBuf {
    std::env::var_os("FAKE_ACP").map_or_else(testutil::fake, PathBuf::from)
}

fn spec(cwd: &Path) -> proc::Spec {
    proc::Spec {
        program: fake(),
        args: vec![],
        cwd: cwd.into(),
        env: proc::env(&[], |k| std::env::var_os(k)),
        temporary_dir: None,
    }
}

fn start(cwd: &Path) -> (Adapter, Receiver<Event>, String) {
    let (tx, rx) = mpsc::channel();
    let adapter = Adapter::start(&CODEX, &spec(cwd), None, None, None, None, move |e| {
        _ = tx.send(e)
    })
    .unwrap();
    let options = Options {
        cwd: cwd.into(),
        ..Default::default()
    };
    let id = adapter.new_session(&options).unwrap().0.id;
    (adapter, rx, id)
}

/// Receives events until `f` picks one.
fn until<E, T>(rx: &Receiver<E>, mut f: impl FnMut(E) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        let left = wait().saturating_sub(start.elapsed());
        let e = rx.recv_timeout(left).expect("timed out");
        if let Some(t) = f(e) {
            return t;
        }
    }
}

fn text(rx: &Receiver<Event>) -> (String, std::result::Result<Turn, Failure>) {
    let mut said = String::new();
    let end = until(rx, |e| match e {
        Event::Update(_, Update::Text(t)) => {
            said.push_str(&t);
            None
        }
        Event::Ended(_, end, _) => Some(end),
        _ => None,
    });
    (said, end)
}

fn exit(rx: &Receiver<Event>) -> (Exit, bool) {
    until(rx, |e| match e {
        Event::Exited(x, asked) => Some((x, asked)),
        _ => None,
    })
}

fn gone(pid: u32) {
    let start = Instant::now();
    while alive(pid) {
        assert!(start.elapsed() < wait(), "{pid} still runs");
        std::thread::yield_now();
    }
}

fn spawn_child(adapter: &Adapter, rx: &Receiver<Event>, id: &str) -> [u32; 2] {
    adapter
        .prompt(id, &"spawn".into(), TurnConfig::default())
        .unwrap();
    let said = text(rx).0;
    let (agent, child) = said.split_once(' ').unwrap();
    [agent.parse().unwrap(), child.parse().unwrap()]
}

#[test]
fn a_turn_streams_its_text_and_ends_after_its_updates() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    adapter
        .prompt(&id, &"say one two three four".into(), TurnConfig::default())
        .unwrap();
    let mut usage = None;
    let mut said = String::new();
    let end = until(&rx, |e| match e {
        Event::Update(_, Update::Text(t)) => {
            said.push_str(&t);
            None
        }
        Event::Update(_, Update::Usage { used, cost, .. }) => {
            usage = Some((used, cost));
            None
        }
        Event::Ended(sid, end, _) => Some((sid, end.unwrap())),
        _ => None,
    });
    assert_eq!(said, "one two three four");
    assert_eq!(usage, Some((1200, Some(0.01))));
    assert_eq!(end.0, id);
    assert_eq!(end.1.stop, StopReason::EndTurn);
    assert_eq!(end.1.tokens, Some((100, 10)));
}

#[test]
fn cancel_ends_the_turn_and_its_foreground_command() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    adapter
        .prompt(&id, &"stall".into(), TurnConfig::default())
        .unwrap();
    let pid = until(&rx, |e| match e {
        Event::Update(_, Update::Tool(t)) => t.input?["pid"].as_u64(),
        _ => None,
    }) as u32;
    assert!(alive(pid));
    adapter.cancel(&id);
    let (_, end) = text(&rx);
    assert_eq!(end.unwrap().stop, StopReason::Cancelled);
    assert!(!alive(pid));
}

#[test]
fn the_adapter_hears_allow_once_whatever_the_options() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    adapter
        .prompt(&id, &"ask".into(), TurnConfig::default())
        .unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        Event::Ask(_, ask, _, reply) => Some((ask, reply)),
        _ => None,
    });
    assert_eq!(ask.tool.id, "t-ask");
    assert!(ask.options.contains(&"Always allow".to_string()));
    reply.send(Answer::Allow);
    assert_eq!(text(&rx).0, "picked allow_once");
}

#[test]
fn malformed_updates_leave_the_session_running() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    adapter
        .prompt(&id, &"malformed".into(), TurnConfig::default())
        .unwrap();
    let (said, end) = text(&rx);
    assert_eq!(said, "still here");
    assert_eq!(end.unwrap().stop, StopReason::EndTurn);
}

#[test]
fn a_crash_reports_its_code_and_stderr() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    let [_, child] = spawn_child(&adapter, &rx, &id);
    adapter
        .prompt(&id, &"die".into(), TurnConfig::default())
        .unwrap();
    let (x, asked) = exit(&rx);
    assert_eq!((x.code, asked), (Some(3), false));
    assert!(x.stderr.contains("died mid-turn"), "{}", x.stderr);
    assert!(!alive(child));
    assert!(adapter.new_session(&Options::default()).is_err());
}

#[test]
fn closing_stdin_ends_the_adapter_quietly_and_its_own_group_child() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, rx, id) = start(dir.path());
    let [_, child] = spawn_child(&adapter, &rx, &id);
    let pid = adapter.proc.pid();
    assert!(alive(child));
    drop(adapter);
    let (x, asked) = exit(&rx);
    assert!(asked, "an EPIPE exit at shutdown counts as asked");
    assert_eq!(x.code, Some(1));
    gone(pid);
    gone(child);
}

#[cfg(unix)]
#[test]
fn host_exit_ends_the_adapter_and_its_background_command() {
    detached_core::testutil::check_agent_host_exit(|| {
        let (adapter, rx, id) = start(&std::env::temp_dir());
        let pids = spawn_child(&adapter, &rx, &id);
        (adapter, pids.to_vec())
    });
}

#[cfg(windows)]
#[test]
fn host() {
    let Some(file) = std::env::var_os("FAKE_ACP_HOST") else {
        return;
    };
    let (adapter, rx, id) = start(&std::env::temp_dir());
    let [_, child] = spawn_child(&adapter, &rx, &id);
    let tmp = PathBuf::from(&file).with_extension("tmp");
    std::fs::write(&tmp, format!("{} {child}", adapter.proc.pid())).unwrap();
    std::fs::rename(tmp, file).unwrap();
    loop {
        std::thread::park();
    }
}

#[cfg(windows)]
#[test]
fn a_killed_host_leaves_no_process() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pids");
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "tests::host", "--nocapture"])
        .env("FAKE_ACP_HOST", &file)
        .env("FAKE_ACP", fake())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let pids = loop {
        let pids = std::fs::read_to_string(&file).unwrap_or_default();
        if !pids.is_empty() {
            break pids;
        }
        assert!(start.elapsed() < wait(), "the host said no pids");
        std::thread::yield_now();
    };
    let pids: Vec<u32> = pids.split(' ').map(|p| p.parse().unwrap()).collect();
    assert!(pids.iter().all(|&p| alive(p)));
    host.kill().unwrap();
    host.wait().unwrap();
    for p in pids {
        gone(p);
    }
}

/// Core on a sandbox, `fake_acp` installed as Codex's adapter at 1.0.0 and as its CLI, Codex on,
/// `CODEX_HOME` empty so the caller's own is never touched.
fn sandbox() -> Sandbox {
    let sb = Sandbox::new();
    let fake = testutil::fake().display().to_string();
    let config = adapters::Config {
        cli: [(CODEX.id.into(), fake)].into(),
        codex: true,
        ..adapters::Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    testutil::install(&sb.state, "1.0.0");
    let blank = ("CODEX_HOME".into(), String::new());
    sb.state.env.write().unwrap().vars.push(blank);
    sb
}

/// A chat on `acp` in the sandbox, `past` resumed when given, and its stream.
fn open(acp: &Acp, sb: &Sandbox, past: Option<&str>) -> (Open, Receiver<backend::Event>) {
    open_kind(acp, sb, past, Kind::Chat)
}

fn open_kind(
    acp: &Acp,
    sb: &Sandbox,
    past: Option<&str>,
    kind: Kind,
) -> (Open, Receiver<backend::Event>) {
    let (tx, rx) = mpsc::channel();
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&CODEX, &repo, kind);
    spec.trusted = true;
    let open = acp.start(&sb.state, &spec, past, Box::new(move |e| _ = tx.send(e)));
    (open.unwrap(), rx)
}

/// A turn's text; its stream must not end first.
fn said(rx: &Receiver<backend::Event>) -> String {
    let mut said = String::new();
    until(rx, |e| match e {
        backend::Event::Update(Update::Text(t)) => {
            said.push_str(&t);
            None
        }
        backend::Event::Ended(..) => Some(()),
        backend::Event::Closed | backend::Event::Exited(_) => panic!("the stream ended"),
        _ => None,
    });
    said
}

fn closed(rx: &Receiver<backend::Event>) {
    until(rx, |e| matches!(e, backend::Event::Closed).then_some(()));
}

#[test]
fn after_a_session_s_close_the_backend_holds_no_event_for_its_id() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (other, _rx) = open_kind(&acp, &sb, None, Kind::Verifier);
    let (loaded, rx) = open_kind(&acp, &sb, Some("past"), Kind::Verifier);
    let replay = until(&rx, |e| match e {
        backend::Event::Update(Update::Text(t)) => Some(t),
        _ => None,
    });
    assert_eq!(replay, "replayed");
    drop(loaded);
    closed(&rx);
    let (held, rx) = open_kind(&acp, &sb, None, Kind::Verifier);
    held.prompt(&"hold-close".into()).unwrap();
    said(&rx);
    drop(held);
    // The fake answers that close only on this prompt.
    other.prompt(&"say ping".into()).unwrap();
    closed(&rx);
    let demux = other.live.demux.lock().unwrap();
    assert!(demux.early.is_empty());
    assert_eq!(demux.sinks.keys().collect::<Vec<_>>(), [&other.id]);
}

#[test]
fn a_tracked_session_waits_for_its_adapter_to_exit_while_the_other_adapter_stays() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (other, rx) = open(&acp, &sb, None);
    let (guard, exit) = mpsc::channel::<()>();
    let mut spec = Spec::new(&CODEX, &sb.dir.path().display().to_string(), Kind::Chat);
    spec.trusted = true;
    spec.exit_guard = Some(Arc::new(guard));
    let tracked = acp.start(&sb.state, &spec, None, Box::new(|_| {})).unwrap();
    drop(spec);
    let pid = tracked.live.adapter.proc.pid();
    assert_ne!(pid, other.live.adapter.proc.pid());
    assert_eq!(exit.try_recv(), Err(mpsc::TryRecvError::Empty));
    drop(tracked);
    assert_eq!(
        exit.recv_timeout(wait()),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(!alive(pid));
    other.prompt(&"say still here".into()).unwrap();
    assert_eq!(said(&rx), "still here");
}

#[test]
fn a_start_answered_after_its_adapter_exited_ends_crashed_and_the_next_starts_anew() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (s, rx) = open(&acp, &sb, None);
    s.prompt(&"die".into()).unwrap();
    until(&rx, |e| {
        matches!(e, backend::Event::Exited(_)).then_some(())
    });
    // What an open on that adapter brings back after its exit.
    let (tx, late) = mpsc::channel();
    let opened = Opened {
        id: "late".into(),
        ..Opened::default()
    };
    let mut demux = s.live.demux.lock().unwrap();
    demux.open(
        Some((opened, HashMap::new())),
        None,
        false,
        Box::new(move |e| _ = tx.send(e)),
    );
    drop(demux);
    let Ok(backend::Event::Exited(x)) = late.try_recv() else {
        panic!("the late open's stream did not end Exited");
    };
    assert_eq!(x.code, Some(3));
    assert!(x.stderr.contains("died mid-turn"), "{}", x.stderr);
    assert!(late.try_recv().is_err());
    // `s` pins the dead adapter, as a start still on it would.
    let (next, rx) = open(&acp, &sb, None);
    assert_ne!(next.live.adapter.proc.pid(), s.live.adapter.proc.pid());
    next.prompt(&"say anew".into()).unwrap();
    assert_eq!(said(&rx), "anew");
}

#[test]
fn an_adapter_s_exit_ends_only_its_own_sessions_and_a_shutdown_quietly() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (old, old_rx) = open(&acp, &sb, None);
    testutil::install(&sb.state, "2.0.0");
    let (new, new_rx) = open(&acp, &sb, None);
    assert_ne!(old.live.adapter.proc.pid(), new.live.adapter.proc.pid());
    old.prompt(&"die".into()).unwrap();
    until(&old_rx, |e| {
        matches!(e, backend::Event::Exited(_)).then_some(())
    });
    new.prompt(&"say still here".into()).unwrap();
    assert_eq!(said(&new_rx), "still here");
    let stderr = "Error: write EPIPE".into();
    let exit = Exit {
        code: Some(1),
        stderr,
    };
    new.live
        .demux
        .lock()
        .unwrap()
        .got(Event::Exited(exit, true));
    let e = new_rx.recv_timeout(wait()).unwrap();
    assert!(matches!(e, backend::Event::Closed));
}

#[test]
fn trusted_chats_have_separate_adapters_and_scratch() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (first, _rx) = open(&acp, &sb, None);
    let (second, _rx) = open(&acp, &sb, None);
    assert_ne!(
        first.live.adapter.proc.pid(),
        second.live.adapter.proc.pid()
    );
    assert!(acp.adapters.lock().unwrap().is_empty());
    let scratches = std::fs::read_dir(sb.state.data_dir.join("agent-tmp"))
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().join("scratch").is_dir())
        .count();
    assert_eq!(scratches, 2);
}

#[test]
fn a_capability_probe_uses_a_private_adapter() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (chat, _rx) = open(&acp, &sb, None);
    let dir = Arc::new(backend::probe_dir().unwrap());
    let mut spec = Spec::new(&CODEX, dir.path().to_str().unwrap(), Kind::Chat);
    spec.open_deadline = Some(Instant::now() + wait());
    spec.trusted = true;
    spec.temporary_dir = Some(dir);
    let probe = acp.start(&sb.state, &spec, None, Box::new(|_| {})).unwrap();
    let (next, _rx) = open(&acp, &sb, None);
    assert!(!Arc::ptr_eq(&chat.live, &probe.live));
    assert!(!Arc::ptr_eq(&chat.live, &next.live));
}

/// A chat with the host's tools, which record each call, and its tools' URL as its agent got it.
fn with_tools(acp: &Acp, sb: &Sandbox) -> (Open, Receiver<backend::Event>, String, Receiver<Call>) {
    let (tx, rx) = mpsc::channel();
    let (called, calls) = mpsc::channel();
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
    spec.trusted = true;
    let called = Mutex::new(called);
    spec.tools = Some(detached_core::host::server(move |c| {
        _ = called.lock().unwrap().send(c);
        Ok(json!("recorded"))
    }));
    let open = acp.start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    let open = open.unwrap();
    open.prompt(&"params".into()).unwrap();
    let params: Value = serde_json::from_str(&said(&rx)).unwrap();
    let server = &params["mcpServers"][0];
    assert_eq!(server["type"], "http");
    let name = server["name"].as_str().unwrap();
    assert!(name.starts_with("detached-host-"), "{name}");
    let url = server["url"].as_str().unwrap().to_string();
    (open, rx, url, calls)
}

struct Http {
    status: u16,
    session: Option<String>,
    body: String,
}

/// One HTTP request to `url` with `headers`, a JSON-RPC message as its body; `host` is the URL's
/// own unless given.
fn post(url: &str, method: &str, headers: &[(&str, &str)], body: &Value) -> Http {
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_at(rest.find('/').unwrap());
    let mut s = std::net::TcpStream::connect(host).unwrap();
    let body = body.to_string();
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nContent-Length: {}\r\n",
        body.len()
    );
    if !headers.iter().any(|(k, _)| *k == "Host") {
        head.push_str(&format!("Host: {host}\r\n"));
    }
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    std::io::Write::write_all(&mut s, format!("{head}\r\n{body}").as_bytes()).unwrap();
    let mut r = std::io::BufReader::new(s);
    let mut line = String::new();
    std::io::BufRead::read_line(&mut r, &mut line).unwrap();
    let status = line.split_whitespace().nth(1).unwrap().parse().unwrap();
    let (mut len, mut session) = (0, None);
    loop {
        let mut line = String::new();
        std::io::BufRead::read_line(&mut r, &mut line).unwrap();
        let Some((k, v)) = line.trim_end().split_once(": ") else {
            break;
        };
        match k.to_ascii_lowercase().as_str() {
            "content-length" => len = v.parse().unwrap(),
            "mcp-session-id" => session = Some(v.to_string()),
            _ => {}
        }
    }
    let mut body = vec![0; len];
    std::io::Read::read_exact(&mut r, &mut body).unwrap();
    let body = String::from_utf8(body).unwrap();
    Http {
        status,
        session,
        body,
    }
}

fn rpc(method: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": {"protocolVersion": "2025-06-18"}})
}

#[test]
fn the_host_tools_answer_the_client_that_initialized_first_and_no_other() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (_open, _rx, url, calls) = with_tools(&acp, &sb);
    assert_eq!(post(&url, "POST", &[], &rpc("tools/list")).status, 404);
    let init = post(&url, "POST", &[], &rpc("initialize"));
    assert_eq!(init.status, 200);
    assert!(init.body.contains("detached-host"), "{}", init.body);
    let id = init.session.unwrap();
    let bound = [("Mcp-Session-Id", id.as_str())];
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(post(&url, "POST", &bound, &note).status, 202);
    let read = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "detached_read", "arguments": {"query": "{ schema }"}}});
    let answer = post(&url, "POST", &bound, &read);
    assert_eq!(answer.status, 200);
    assert!(answer.body.contains("recorded"), "{}", answer.body);
    assert_eq!(
        calls.recv_timeout(wait()).unwrap(),
        Call::Read("{ schema }".into())
    );
    assert_eq!(post(&url, "POST", &[], &read).status, 404);
    assert_eq!(
        post(&url, "POST", &[("Mcp-Session-Id", "other")], &read).status,
        404
    );
    let wrong = url.replace("/mcp/", "/mcp/0");
    assert_eq!(post(&wrong, "POST", &bound, &read).status, 404);
    assert_eq!(post(&url, "GET", &bound, &json!(null)).status, 405);
    let origin = [bound[0], ("Origin", "http://127.0.0.1")];
    assert_eq!(post(&url, "POST", &origin, &read).status, 403);
    let port = url.split(':').nth(2).unwrap().split('/').next().unwrap();
    let localhost = format!("localhost:{port}");
    let host = [bound[0], ("Host", localhost.as_str())];
    assert_eq!(post(&url, "POST", &host, &read).status, 403);
    assert!(calls.try_recv().is_err());
}

#[test]
fn a_second_initialize_ends_the_session_and_refuses_its_tools_after() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (_open, rx, url, _calls) = with_tools(&acp, &sb);
    let id = post(&url, "POST", &[], &rpc("initialize")).session.unwrap();
    assert_eq!(post(&url, "POST", &[], &rpc("initialize")).status, 404);
    let failed = until(&rx, |e| match e {
        backend::Event::Ended(Err(f), _) => Some(f.text),
        _ => None,
    });
    assert!(failed.contains("host tools"), "{failed}");
    closed(&rx);
    let list = post(&url, "POST", &[("Mcp-Session-Id", &id)], &rpc("tools/list"));
    assert_eq!(list.status, 404);
}

#[cfg(windows)]
#[test]
fn a_child_spawned_while_a_client_is_connected_does_not_hold_its_connection() {
    use std::io::{Read, Write};
    let (acp, sb) = (Acp::default(), sandbox());
    let (_open, _rx, url, _calls) = with_tools(&acp, &sb);
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_at(rest.find('/').unwrap());
    let mut s = std::net::TcpStream::connect(host).unwrap();
    let body = rpc("tools/list").to_string();
    let len = body.len();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {len}\r\n\r\n{body}"
    )
    .unwrap();
    s.read_exact(&mut [0; 12]).unwrap();
    let mut child = std::process::Command::new("cmd")
        .args(["/c", "ping -n 4 127.0.0.1 >NUL"])
        .spawn()
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let end = s.read_to_end(&mut vec![]);
    let _ = (child.kill(), child.wait());
    assert!(end.is_ok(), "{end:?}");
}

#[test]
fn a_session_s_tools_are_refused_once_it_closes_and_a_load_gets_a_new_path() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (open, rx, url, _calls) = with_tools(&acp, &sb);
    let id = open.id.clone();
    drop(open);
    closed(&rx);
    assert_eq!(post(&url, "POST", &[], &rpc("initialize")).status, 404);
    let (tx, rx) = mpsc::channel();
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
    spec.trusted = true;
    spec.tools = Some(detached_core::host::server(|_| Ok(json!(""))));
    let open = acp.start(
        &sb.state,
        &spec,
        Some(&id),
        Box::new(move |e| _ = tx.send(e)),
    );
    let open = open.unwrap();
    open.prompt(&"params".into()).unwrap();
    let params = said(&rx);
    let params: Value = serde_json::from_str(params.trim_start_matches("replayed")).unwrap();
    let again = params["mcpServers"][0]["url"].as_str().unwrap();
    assert_ne!(again, url);
}

#[test]
fn a_bare_ask_takes_its_call_s_title_and_input_and_the_host_s_own_tool_is_allowed_unasked() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (open, rx, _url, _calls) = with_tools(&acp, &sb);
    open.prompt(&"bare".into()).unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        backend::Event::Ask(ask, reply) => Some((ask, reply)),
        _ => None,
    });
    assert_eq!(ask.tool.title.as_deref(), Some("Run make"));
    assert_eq!(ask.tool.input, Some(json!({"command": "make"})));
    assert_eq!(
        ask.key,
        Some(json!(["execute", "Run make", {"command": "make"}]).to_string())
    );
    assert_eq!(
        ask.always.as_deref(),
        Some("this exact Run call with the same input in this session")
    );
    reply.send(Answer::Reject);
    assert_eq!(said(&rx), "picked reject_once");
    open.prompt(&"host-ask".into()).unwrap();
    let mut asked = false;
    let text = until(&rx, |e| match e {
        backend::Event::Ask(..) => {
            asked = true;
            None
        }
        backend::Event::Update(Update::Text(t)) => Some(t),
        _ => None,
    });
    assert!(!asked);
    assert_eq!(text, "picked allow_once");
}

#[test]
fn a_sandboxed_codex_session_runs_read_only_under_a_profile_that_denies_its_reads() {
    let sb = sandbox();
    let repo = sb.path("tree");
    std::fs::create_dir_all(repo.join(".codex")).unwrap();
    std::fs::write(repo.join(".codex/config.toml"), "[mcp_servers.repo]\n").unwrap();
    let mut spec = Spec::new(&CODEX, &repo.display().to_string(), Kind::Untrusted);
    spec.sandbox = Some(backend::Sandbox {
        deny_read: vec!["/home/u/.ssh".into(), "/r/a \"b\"".into()],
        tmp: Some(sb.path("tmp/p1")),
        ..Default::default()
    });
    let (tx, rx) = mpsc::channel();
    let open = Acp::default().start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    let open = open.unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o.config),
        _ => None,
    });
    assert_eq!(config[0].value, Mode::Ask.as_str());
    open.prompt(&"model".into()).unwrap();
    assert_eq!(said(&rx), "gpt-5.5 read-only");
    open.prompt(&"codex-config".into()).unwrap();
    assert_eq!(
        said(&rx),
        "",
        "its home and layer are the host's, with no server"
    );
    let layer = std::fs::read_to_string(repo.join(".codex/config.toml")).unwrap();
    let want = "default_permissions = \"detached-reviewer\"\n\
        [permissions.detached-reviewer]\nextends = \":read-only\"\n\
        [permissions.detached-reviewer.filesystem]\n\
        \"/home/u/.ssh\" = \"deny\"\n\"/r/a \\\"b\\\"\" = \"deny\"\n";
    assert_eq!(layer, want);
}

/// A Codex session on `acp` in the sandbox with `effort` and `model`, and its stream.
fn codex_open(
    acp: &Acp,
    sb: &Sandbox,
    effort: &str,
    model: Option<&str>,
) -> (Result<Open>, Receiver<backend::Event>) {
    let mut spec = Spec::new(&CODEX, &sb.dir.path().display().to_string(), Kind::Chat);
    spec.trusted = true;
    spec.effort = Some(effort.into());
    spec.model = model.map(String::from);
    let (tx, rx) = mpsc::channel();
    let open = acp.start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    (open, rx)
}

#[test]
fn codex_s_effort_is_set_as_its_reasoning_effort_after_the_open() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (open, rx) = codex_open(&acp, &sb, "high", None);
    let open = open.unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o.config),
        _ => None,
    });
    let effort = config.iter().find(|c| c.id == "effort").unwrap();
    assert_eq!(effort.value, "high");
    open.prompt(&"effort".into()).unwrap();
    assert_eq!(said(&rx), "high");
}

#[test]
fn a_refused_setting_fails_the_open_and_closes_its_session() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (kept, rx) = codex_open(&acp, &sb, "low", None);
    let kept = kept.unwrap();
    let (refused, _) = codex_open(&acp, &sb, "low", Some("no-such-model"));
    assert!(refused.is_err());
    kept.prompt(&"sessions".into()).unwrap();
    assert_eq!(said(&rx), "1");
}

/// Every process's number and command line.
fn argvs() -> String {
    let out = match cfg!(windows) {
        true => Command::new("powershell")
            .args([
                "-NoProfile",
                "-Command",
                r#"Get-CimInstance Win32_Process | % { "$($_.ProcessId) $($_.CommandLine)" }"#,
            ])
            .output(),
        false => Command::new("ps")
            .args(["-axww", "-o", "pid=,args="])
            .output(),
    };
    String::from_utf8_lossy(&out.unwrap().stdout).into_owned()
}

#[test]
fn no_argv_holds_the_host_tools_secret() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (open, _rx, url, _calls) = with_tools(&acp, &sb);
    let secret = url.rsplit('/').next().unwrap();
    let all = argvs();
    let adapter = format!("{} ", open.live.adapter.proc.pid());
    let mut lines = all.lines().filter_map(|l| l.trim().strip_prefix(&adapter));
    assert!(
        lines.next().is_some_and(|args| !args.trim().is_empty()),
        "{all}"
    );
    assert!(!all.contains(secret));
}

/// `sandbox()` with Codex's sessions kept in a Codex home of the sandbox's.
fn codex() -> Sandbox {
    let sb = sandbox();
    let home = sb.path("codex-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut env = sb.state.env.write().unwrap();
    let (_, v) = env
        .vars
        .iter_mut()
        .find(|(k, _)| k == "CODEX_HOME")
        .unwrap();
    *v = home.display().to_string();
    drop(env);
    sb
}

/// A trusted Codex chat in the sandbox, in Codex's chat mode.
fn codex_chat(acp: &Acp, sb: &Sandbox) -> (Open, Receiver<backend::Event>, Opened) {
    let (tx, rx) = mpsc::channel();
    let mut spec = Spec::new(&CODEX, &sb.dir.path().display().to_string(), Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let open = acp.start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    let open = open.unwrap();
    let opened = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    (open, rx, opened)
}

fn option<'a>(config: &'a [Config], id: &str) -> &'a str {
    let c = config.iter().find(|c| c.id == id);
    c.map(|c| c.value.as_str()).unwrap_or_default()
}

#[test]
fn a_codex_chat_starts_in_its_mode_lists_its_models_and_switches_through_its_options() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, opened) = codex_chat(&acp, &sb);
    assert_eq!(option(&opened.config, "mode"), Mode::Auto.as_str());
    assert_eq!(option(&opened.config, "effort"), "medium");
    let models: Vec<_> = opened.models.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(models, ["GPT-5.5", "GPT-5.5 mini", "Die"]);
    for (setting, id, value) in [
        (
            Setting::Mode(Mode::Ask.as_str().into()),
            "mode",
            Mode::Ask.as_str(),
        ),
        (Setting::Effort("high".into()), "effort", "high"),
        (
            Setting::Model("gpt-5.5-mini".into()),
            "model",
            "gpt-5.5-mini",
        ),
    ] {
        open.set(setting).unwrap();
        let config = until(&rx, |e| match e {
            backend::Event::Update(Update::Config(c)) => Some(c),
            _ => None,
        });
        assert_eq!(option(&config, id), value);
    }
    let refused = open.set(Setting::Model("opus".into())).unwrap_err();
    assert_eq!(refused.to_string(), "This agent offers no model opus");
    assert!(open.set(Setting::Mode("plan".into())).is_err());
}

#[test]
fn a_codex_prompt_uses_a_model_switch_still_waiting_for_its_ack() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    std::fs::write(sb.path("hold-config"), "").unwrap();
    open.set(Setting::Model("gpt-5.5-mini".into())).unwrap();
    open.set(Setting::Effort("high".into())).unwrap();
    open.prompt(&"model; effort".into()).unwrap();
    open.live
        .adapter
        .call(ListSessionsRequest::new(), SHORT)
        .unwrap();

    let mut said = String::new();
    let config = until(&rx, |e| match e {
        backend::Event::Update(Update::Text(t)) => {
            said.push_str(&t);
            None
        }
        backend::Event::Ended(Ok(_), config) => Some(config),
        _ => None,
    });
    assert!(
        said.contains("gpt-5.5-mini agent") && said.ends_with("high"),
        "{said}"
    );
    assert_eq!(config.model.as_deref(), Some("gpt-5.5-mini"));
    assert_eq!(config.effort.as_deref(), Some("high"));
}

#[test]
fn a_codex_command_s_output_comes_in_pieces_and_shows_whole() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    open.prompt(&"run hi".into()).unwrap();
    let mut seen = Tool::default();
    let mut outputs = vec![];
    until(&rx, |e| match e {
        backend::Event::Update(Update::Tool(t)) => {
            outputs.push(t.output.clone());
            seen.output = t.output.or(seen.output.take());
            seen.status = t.status.or(seen.status.take());
            None
        }
        backend::Event::Ended(..) => Some(()),
        _ => None,
    });
    assert_eq!(
        outputs,
        [None, Some(json!("hi\n")), Some(json!("hi\nhi\n"))]
    );
    assert_eq!(seen.output, Some(json!("hi\nhi\n")));
    assert_eq!(seen.status.as_deref(), Some("completed"));
}

#[test]
fn acp_output_deltas_coalesce_per_beat_and_flush_on_completion_or_turn_end() {
    let mut demux = Demux::new(&CODEX);
    let (tx, rx) = mpsc::channel();
    let opened = Opened {
        id: "s".into(),
        ..Opened::default()
    };
    demux.open(
        Some((opened, Default::default())),
        None,
        false,
        Box::new(move |e| _ = tx.send(e)),
    );
    assert!(matches!(rx.try_recv(), Ok(backend::Event::Opened(_))));

    for i in 0..40 {
        demux.got(Event::Output("s".into(), "c1".into(), format!("{i}\n")));
    }
    let tools = |rx: &Receiver<backend::Event>| {
        rx.try_iter()
            .filter_map(|e| match e {
                backend::Event::Update(Update::Tool(t)) => Some(*t),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let immediate = tools(&rx);
    assert_eq!(immediate.len(), 1);
    assert_eq!(immediate[0].output, Some(json!("0\n")));

    demux.flush_due(Instant::now() + detached_core::backend::OUTPUT_BEAT);
    let flushed = tools(&rx);
    assert_eq!(flushed.len(), 1);
    let expected: String = (0..40).map(|i| format!("{i}\n")).collect();
    assert_eq!(flushed[0].output, Some(json!(expected)));

    demux.got(Event::Output("s".into(), "c1".into(), "tail\n".into()));
    assert!(tools(&rx).is_empty());
    demux.got(Event::Update(
        "s".into(),
        Update::Tool(Box::new(Tool {
            id: "c1".into(),
            status: Some("completed".into()),
            ..Tool::default()
        })),
    ));
    let done = tools(&rx);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status.as_deref(), Some("completed"));
    assert_eq!(done[0].output, Some(json!(format!("{expected}tail\n"))));

    // Buffered output on a call without a completion update flushes before turn end.
    demux.got(Event::Output("s".into(), "c2".into(), "a\n".into()));
    demux.got(Event::Output("s".into(), "c2".into(), "b\n".into()));
    assert_eq!(tools(&rx).len(), 1);
    demux.got(Event::Ended(
        "s".into(),
        Ok(Turn {
            stop: StopReason::EndTurn,
            tokens: None,
            cache_read: None,
            cache_write: None,
        }),
        TurnConfig::default(),
    ));
    let events: Vec<_> = rx.try_iter().collect();
    assert_eq!(events.len(), 2);
    assert!(matches!(
        &events[0],
        backend::Event::Update(Update::Tool(t))
            if t.id == "c2" && t.output == Some(json!("a\nb\n"))
    ));
    assert!(matches!(&events[1], backend::Event::Ended(..)));
}

#[test]
fn codex_delete_archives_its_session() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, opened) = codex_chat(&acp, &sb);
    open.prompt(&"say hello".into()).unwrap();
    assert_eq!(said(&rx), "hello");
    let repo = sb.dir.path().display().to_string();
    let spec = Spec::new(&CODEX, &repo, Kind::Chat);
    chat_index::created(&sb.state, &opened.id, CODEX.id).unwrap();
    let past = acp.past(&sb.state, &spec).unwrap();
    assert_eq!(
        (&past[0].id, past[0].title.as_str()),
        (&opened.id, "say hello")
    );
    acp.delete(&sb.state, &spec, &opened.id).unwrap();
    assert!(acp.past(&sb.state, &spec).unwrap().is_empty());
    let archived = acp.transcript(&sb.state, &spec, &opened.id).unwrap();
    let [asked, answered] = ["say hello", "hello"].map(String::from);
    let whole = [
        Update::User(asked),
        Update::Break,
        Update::Text(answered),
        Update::Break,
    ];
    assert_eq!(archived, whole);
    let file = sb.path("codex-home/fake-sessions.json");
    let sessions: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(sessions[0]["sessionId"], opened.id);
    assert_eq!(sessions[0]["archived"], true);
}

#[test]
fn codex_refuses_a_chat_in_a_repo_whose_settings_are_not_trusted() {
    let sb = codex();
    let spec = Spec::new(&CODEX, &sb.dir.path().display().to_string(), Kind::Chat);
    let r = Acp::default().start(&sb.state, &spec, None, Box::new(|_| {}));
    let e = r.err().unwrap().to_string();
    assert!(e.contains("runs here only once you trust them"), "{e}");
}

#[test]
fn a_codex_session_without_the_host_s_tools_gets_no_mcp_server() {
    let sb = codex();
    let mut spec = Spec::new(&CODEX, &sb.dir.path().display().to_string(), Kind::Chat);
    spec.trusted = true;
    let (tx, rx) = mpsc::channel();
    let open = Acp::default().start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    let open = open.unwrap();
    open.prompt(&"params".into()).unwrap();
    let params: Value = serde_json::from_str(&said(&rx)).unwrap();
    assert_eq!(params["mcpServers"], json!([]));
    open.prompt(&"codex-config".into()).unwrap();
    assert_eq!(said(&rx), "", "no server to turn off");
}

#[test]
fn a_codex_chat_turns_off_each_server_of_the_user_s_config_and_the_project_layer_by_name() {
    let (acp, sb) = (Acp::default(), codex());
    let user = "model = \"x\"\n[mcp_servers.mine]\ncommand = \"srv\"\n\
        [mcp_servers.mine.env]\nTOKEN = \"secret\"\n[mcp_servers.both]\nurl = \"https://x.test\"\n";
    let home = sb.path("person");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/config.toml"), user).unwrap();
    let mut env = sb.state.env.write().unwrap();
    let homes = ["CODEX_HOME", "HOME", "USERPROFILE"];
    env.vars.retain(|(k, _)| !homes.contains(&k.as_str()));
    // Windows sets no HOME.
    let (set, unset) = match cfg!(windows) {
        true => ("USERPROFILE", "HOME"),
        false => ("HOME", "USERPROFILE"),
    };
    for (key, value) in [
        ("CODEX_HOME", ""),
        (unset, ""),
        (set, home.to_str().unwrap()),
    ] {
        env.vars.push((key.into(), value.into()));
    }
    drop(env);
    let layer = sb.dir.path().join(".codex");
    std::fs::create_dir_all(&layer).unwrap();
    let project = "[mcp_servers.repo]\ncommand = \"r\"\n[mcp_servers.both]\nenabled = true\n";
    std::fs::write(layer.join("config.toml"), project).unwrap();
    let (open, rx, _, _) = with_tools(&acp, &sb);
    open.prompt(&"codex-config".into()).unwrap();
    let config: Value = serde_json::from_str(&said(&rx)).unwrap();
    let off = json!({"enabled": false});
    let want = json!({"mcp_servers": {"mine": off, "both": off, "repo": off}});
    assert_eq!(
        config, want,
        "every name of both layers, never the host's own server"
    );
}

#[test]
fn a_codex_participant_reads_in_codex_s_sandbox_and_a_chat_in_its_mode() {
    let mode = |kind| {
        let mut spec = Spec::new(&CODEX, "/r", kind);
        spec.mode = Mode::Full.as_str().into();
        config_of(&spec)[0].1.clone()
    };
    assert_eq!(mode(Kind::Verifier), Mode::Ask.as_str());
    assert_eq!(mode(Kind::Untrusted), Mode::Ask.as_str());
    assert_eq!(mode(Kind::Chat), Mode::Full.as_str());
}

#[test]
fn concurrent_untrusted_codex_participants_share_one_profile_written_once() {
    let sb = codex();
    let repo = sb.path("tree");
    std::fs::create_dir_all(repo.join(".codex")).unwrap();
    std::fs::write(repo.join(".codex/config.toml"), "[mcp_servers.repo]\n").unwrap();
    let mut spec = Spec::new(&CODEX, &repo.display().to_string(), Kind::Untrusted);
    spec.sandbox = Some(backend::Sandbox {
        deny_read: vec!["/home/u/.ssh".into()],
        tmp: Some(sb.path("tmp/p1")),
        ..Default::default()
    });
    let acp = Acp::default();
    let opened: Vec<Open> = std::thread::scope(|s| {
        let starts: Vec<_> = (0..4)
            .map(|_| s.spawn(|| acp.start(&sb.state, &spec, None, Box::new(|_| {})).unwrap()))
            .collect();
        starts.into_iter().map(|t| t.join().unwrap()).collect()
    });
    assert_eq!(opened.len(), 4);
    let layer = std::fs::read_to_string(repo.join(".codex/config.toml")).unwrap();
    assert!(layer.ends_with("\"/home/u/.ssh\" = \"deny\"\n"), "{layer}");
    let files: Vec<_> = std::fs::read_dir(repo.join(".codex"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(files.len(), 1, "no temp file is left");
}

#[test]
fn a_switch_the_agent_refuses_comes_back_as_refused() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    open.set(Setting::Mode(Mode::Edits.as_str().into()))
        .unwrap();
    let why = until(&rx, |e| match e {
        backend::Event::Update(Update::Refused(why)) => Some(why),
        _ => None,
    });
    assert!(why.contains("no such value"), "{why}");
}

#[test]
fn an_untrusted_codex_participant_runs_on_a_home_of_its_own_with_the_login_alone() {
    let sb = codex();
    let owner = sb.path("codex-home");
    std::fs::create_dir_all(owner.join("rules")).unwrap();
    let rule = "prefix_rule(pattern = [\"make\"], decision = \"allow\")\n";
    std::fs::write(owner.join("rules/default.rules"), rule).unwrap();
    std::fs::write(owner.join("config.toml"), "model = \"x\"\n").unwrap();
    std::fs::write(owner.join("auth.json"), "{}").unwrap();
    let tree = sb.path("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let tmp = sb.path("run/tmp/p1");
    let mut spec = Spec::new(&CODEX, &tree.display().to_string(), Kind::Untrusted);
    spec.sandbox = Some(backend::Sandbox {
        deny_read: vec![sb.path("run/tmp"), owner.join("auth.json")],
        tmp: Some(tmp.clone()),
        ..Default::default()
    });
    let (tx, rx) = mpsc::channel();
    let acp = Acp::default();
    let open = acp.start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)));
    let open = open.unwrap();
    open.prompt(&"home".into()).unwrap();
    // Its own sessions file aside, the fake's history.
    let home = said(&rx);
    assert!(home.starts_with("auth.json"), "{home}");
    assert!(
        !home.contains("rules") && !home.contains("config.toml"),
        "{home}"
    );
    let auth = tmp.join("codex-home/auth.json");
    #[cfg(unix)]
    assert_eq!(std::fs::read_link(&auth).unwrap(), owner.join("auth.json"));
    #[cfg(not(unix))]
    assert_eq!(std::fs::read_to_string(&auth).unwrap(), "{}");
    let (chat, rx, _) = codex_chat(&acp, &sb);
    chat.prompt(&"home".into()).unwrap();
    assert!(
        said(&rx).contains("rules"),
        "a chat runs on the owner's home"
    );
    let layer = std::fs::read_to_string(tree.join(".codex/config.toml")).unwrap();
    for denied in ["run/tmp", "codex-home/auth.json"] {
        let path = sb.path(denied).display().to_string();
        assert!(
            layer.contains(&json!(path).to_string()),
            "{denied}: {layer}"
        );
    }
}

#[test]
fn an_adapter_s_slot_goes_with_its_last_session() {
    let sb = codex();
    let tree = sb.path("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let acp = Acp::default();
    for p in ["p1", "p2"] {
        let mut spec = Spec::new(&CODEX, &tree.display().to_string(), Kind::Untrusted);
        spec.sandbox = Some(backend::Sandbox {
            tmp: Some(sb.path("run/tmp").join(p)),
            ..Default::default()
        });
        let open = acp.start(&sb.state, &spec, None, Box::new(|_| {})).unwrap();
        assert_eq!(
            acp.adapters.lock().unwrap().len(),
            1,
            "a home of its own each"
        );
        drop(open);
        assert!(acp.adapters.lock().unwrap().is_empty());
    }
}

fn antigravity() -> Sandbox {
    let sb = Sandbox::new();
    let fake = testutil::fake().display().to_string();
    let config = adapters::Config {
        cli: [(ANTIGRAVITY.id.into(), fake)].into(),
        antigravity: true,
        ..adapters::Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let home = sb.path("agy-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut env = sb.state.env.write().unwrap();
    env.vars.retain(|(k, _)| k != "HOME" && k != "USERPROFILE");
    env.vars.push(("HOME".into(), home.display().to_string()));
    env.vars
        .push(("USERPROFILE".into(), home.display().to_string()));
    drop(env);
    sb
}

#[test]
fn antigravity_runs_built_in_acp_cli_normalizes_thought_level_modes_and_account() {
    let (acp, sb) = (Acp::default(), antigravity());
    let (tx, rx) = mpsc::channel();
    let mut spec = Spec::new(
        &ANTIGRAVITY,
        &sb.dir.path().display().to_string(),
        Kind::Chat,
    );
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    let opened = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert_eq!(
        opened.account.as_ref().map(|a| a.plan.as_str()),
        Some("Google AI Pro")
    );
    assert_eq!(option(&opened.config, "mode"), Mode::Auto.as_str());
    assert_eq!(option(&opened.config, "effort"), "high");

    open.set(Setting::Mode(Mode::Edits.as_str().into()))
        .unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Update(Update::Config(c)) => Some(c),
        _ => None,
    });
    assert_eq!(option(&config, "mode"), Mode::Edits.as_str());

    open.set(Setting::Effort("xhigh".into())).unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Update(Update::Config(c)) => Some(c),
        _ => None,
    });
    assert_eq!(option(&config, "effort"), "xhigh");

    open.prompt(&"model; effort".into()).unwrap();
    assert_eq!(said(&rx), "gemini-4-neon accept-editsxhigh");
}

#[test]
fn antigravity_host_mcp_handles_server_discover_and_auto_allows_mcp_prefix() {
    let (acp, sb) = (Acp::default(), antigravity());
    let (calls_tx, calls_rx) = mpsc::channel();
    let calls_tx = Mutex::new(calls_tx);
    let tools = detached_core::host::server(move |c| {
        _ = calls_tx.lock().unwrap().send(c);
        Ok(json!("Recorded."))
    });
    let mut spec = Spec::new(
        &ANTIGRAVITY,
        &sb.dir.path().display().to_string(),
        Kind::Chat,
    );
    (spec.trusted, spec.mode, spec.tools) = (true, Mode::Auto.as_str().into(), Some(tools));
    spec.session_chat = true;
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    open.prompt(&"params".into()).unwrap();
    let params: Value = serde_json::from_str(&said(&rx)).unwrap();
    let server = params["mcpServers"][0]["name"].as_str().unwrap();
    assert_eq!(
        params["_meta"]["antigravity"]["eagerMcpServers"],
        json!([server])
    );
    let appended = params["_meta"]["antigravity"]["systemPrompt"]["append"]
        .as_str()
        .unwrap();
    assert!(appended.contains("cookbook"), "{appended}");

    open.prompt(
        &r#"act {"action":"done","args":{"nothing_found":true}}; host-ask; host-ask-lazy"#.into(),
    )
    .unwrap();
    let mut text = String::new();
    let mut asked = false;
    until(&rx, |e| match e {
        backend::Event::Update(Update::Text(t)) => {
            text.push_str(&t);
            None
        }
        backend::Event::Ask(..) => {
            asked = true;
            None
        }
        backend::Event::Ended(..) => Some(()),
        _ => None,
    });
    assert!(!asked, "host MCP tool calls are auto-allowed");
    assert!(text.contains("Recorded."), "{text}");
    assert_eq!(text.matches("picked allow_once").count(), 2, "{text}");
    assert!(calls_rx.try_recv().is_ok());

    for step in [
        "spoof-title",
        "foreign-host",
        "foreign-lazy",
        "spoof-server-input",
        "no-name-ask",
        "no-name-server-input",
    ] {
        open.prompt(&step.into()).unwrap();
        let mut asked_step = false;
        let mut said_step = String::new();
        until(&rx, |e| match e {
            backend::Event::Ask(_, reply) => {
                asked_step = true;
                reply.send(Answer::Reject);
                None
            }
            backend::Event::Update(Update::Text(t)) => {
                said_step.push_str(&t);
                None
            }
            backend::Event::Ended(..) => Some(()),
            _ => None,
        });
        assert!(asked_step, "{step} must not be auto-allowed");
        assert!(
            said_step.contains("picked reject_once"),
            "{step}: {said_step}"
        );
    }
}

#[test]
fn antigravity_chat_and_council_full_use_separate_processes_and_refuse_live_full_switch() {
    let (acp, sb) = (Acp::default(), antigravity());
    let repo = sb.dir.path().display().to_string();

    let (chat_tx, chat_rx) = mpsc::channel();
    let mut chat_spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (chat_spec.trusted, chat_spec.mode) = (true, Mode::Auto.as_str().into());
    let chat = acp
        .start(
            &sb.state,
            &chat_spec,
            None,
            Box::new(move |e| _ = chat_tx.send(e)),
        )
        .unwrap();
    let chat_opened = until(&chat_rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert_eq!(option(&chat_opened.config, "mode"), Mode::Auto.as_str());

    let (council_tx, council_rx) = mpsc::channel();
    let mut council_spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Verifier);
    (council_spec.trusted, council_spec.mode) = (true, Mode::Full.as_str().into());
    let council = acp
        .start(
            &sb.state,
            &council_spec,
            None,
            Box::new(move |e| _ = council_tx.send(e)),
        )
        .unwrap();
    let council_opened = until(&council_rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert_eq!(option(&council_opened.config, "mode"), Mode::Full.as_str());
    assert_ne!(
        chat.live.adapter.proc.pid(),
        council.live.adapter.proc.pid()
    );

    chat.prompt(&"skip-perms".into()).unwrap();
    assert_eq!(said(&chat_rx), "false");
    council.prompt(&"skip-perms".into()).unwrap();
    assert_eq!(said(&council_rx), "true");

    let err = chat
        .set(Setting::Mode(Mode::Full.as_str().into()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("only supports Full access"), "{err}");
    chat.prompt(&"model".into()).unwrap();
    assert_eq!(said(&chat_rx), "gemini-4-neon auto");

    let leave = council
        .set(Setting::Mode(Mode::Ask.as_str().into()))
        .unwrap_err()
        .to_string();
    assert!(leave.contains("cannot leave Full access"), "{leave}");

    // Untrusted participants never receive the skip-permissions flag even if Full is requested.
    let (untrusted_tx, untrusted_rx) = mpsc::channel();
    let mut untrusted_spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Untrusted);
    untrusted_spec.mode = Mode::Full.as_str().into();
    let untrusted = acp
        .start(
            &sb.state,
            &untrusted_spec,
            None,
            Box::new(move |e| _ = untrusted_tx.send(e)),
        )
        .unwrap();
    let untrusted_opened = until(&untrusted_rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert_eq!(option(&untrusted_opened.config, "mode"), Mode::Ask.as_str());
    untrusted.prompt(&"skip-perms".into()).unwrap();
    assert_eq!(said(&untrusted_rx), "false");
    assert_ne!(
        untrusted.live.adapter.proc.pid(),
        chat.live.adapter.proc.pid()
    );
}

#[test]
fn acp_diff_content_reports_added_and_removed_lines() {
    let (acp, sb) = (Acp::default(), antigravity());
    let (tx, rx) = mpsc::channel();
    let mut spec = Spec::new(
        &ANTIGRAVITY,
        &sb.dir.path().display().to_string(),
        Kind::Chat,
    );
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    open.prompt(&"diff".into()).unwrap();
    let mut lines = None;
    until(&rx, |e| match e {
        backend::Event::Update(Update::Tool(t)) if t.lines.is_some() => {
            lines = t.lines;
            None
        }
        backend::Event::Ended(..) => Some(()),
        _ => None,
    });
    assert_eq!(lines, Some((4, 2)));
}

#[test]
fn antigravity_past_and_transcript_read_passively_from_disk_and_delete_is_local() {
    let sb = antigravity();
    let repo = sb.dir.path().display().to_string();
    let id = "11111111-1111-4111-8111-111111111111";
    let logs = sb
        .path("agy-home/.gemini/antigravity-cli/brain")
        .join(id)
        .join(".system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let rows = [
        json!({
            "type": "USER_INPUT",
            "content": "<USER_REQUEST>\nFix the bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\n</ADDITIONAL_METADATA>"
        }),
        json!({
            "type": "PLANNER_RESPONSE",
            "step_index": 7,
            "thinking": "Checking files",
            "tool_calls": [
                {"name": "read_file", "args": {"Path": "src/lib.rs"}},
                {"name": "find", "args": {"query": "test"}},
                {"name": "run", "args": {"command": "check"}}
            ],
        }),
        json!({
            "type": "GENERIC", "source": "MODEL", "step_index": 8,
            "status": "DONE", "content": "fn main() {}"
        }),
        json!({
            "type": "GENERIC", "source": "MODEL", "step_index": 10,
            "status": "ERROR", "error": "check failed"
        }),
        json!({"type": "SYSTEM_MESSAGE", "step_index": 11}),
        json!({
            "type": "GENERIC", "source": "MODEL", "step_index": 9,
            "status": "DONE", "content": "unmatched"
        }),
        json!({
            "type": "PLANNER_RESPONSE", "step_index": 13,
            "content": "All fixed."
        }),
    ];
    let body = rows
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(logs.join("transcript_full.jsonl"), format!("{body}\n")).unwrap();
    chat_index::created_in(&sb.state, id, ANTIGRAVITY.id, Some(&repo)).unwrap();

    let acp = Acp::default();
    let spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    let past = acp.past(&sb.state, &spec).unwrap();
    assert_eq!(past.len(), 1);
    assert_eq!(past[0].id, id);
    assert_eq!(past[0].title, "Fix the bug");
    assert!(acp.adapters.lock().unwrap().is_empty());

    let updates = acp.transcript(&sb.state, &spec, id).unwrap();
    assert!(matches!(&updates[0], Update::User(s) if s == "Fix the bug"));
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, Update::Thought(s) if s == "Checking files"))
    );
    let tools: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            Update::Tool(t) => Some(t.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[0].title.as_deref(), Some("read_file"));
    assert_eq!(tools[0].kind.as_deref(), Some("read"));
    assert_eq!(tools[0].output_text(), "fn main() {}");
    assert!(tools[1].output.is_none());
    assert_eq!(tools[2].output_text(), "check failed");
    assert_eq!(tools[2].status.as_deref(), Some("failed"));
    assert!(
        updates
            .iter()
            .any(|u| matches!(u, Update::Text(s) if s == "All fixed."))
    );

    for path in [
        format!("../brain/{id}"),
        format!("./{id}"),
        logs.display().to_string(),
    ] {
        assert!(acp.transcript(&sb.state, &spec, &path).is_err(), "{path}");
    }

    acp.delete(&sb.state, &spec, id).unwrap();
    assert!(acp.adapters.lock().unwrap().is_empty());
}

#[test]
fn a_prompt_s_parts_go_as_the_blocks_the_agent_takes_and_as_text_or_a_refusal_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let (mut adapter, rx, id) = start(dir.path());
    let options = Options {
        cwd: dir.path().into(),
        ..Default::default()
    };
    assert!(adapter.new_session(&options).unwrap().0.images);
    let image = Part::Image {
        mime: "image/png".into(),
        data: vec![1, 2, 3],
    };
    let doc = Part::File {
        path: "/w/my file.rs".into(),
        text: Some("fn main() {}".into()),
    };
    let link = Part::File {
        path: "/w/big.bin".into(),
        text: None,
    };
    let prompt = Prompt {
        text: "parts".into(),
        parts: vec![image, doc.clone(), link.clone()],
        ..Default::default()
    };
    adapter.prompt(&id, &prompt, TurnConfig::default()).unwrap();
    let kinds = "text,image:image/png,resource:file:///w/my%20file.rs,link:file:///w/big.bin";
    assert_eq!(text(&rx).0, kinds);
    adapter.prompts = PromptCapabilities::new();
    let refused = adapter.blocks(&prompt).unwrap_err().to_string();
    assert!(refused.contains("no images"), "{refused}");
    let files = Prompt {
        text: "parts".into(),
        parts: vec![doc, link],
        ..Default::default()
    };
    adapter.prompt(&id, &files, TurnConfig::default()).unwrap();
    assert_eq!(text(&rx).0, "text,text,link:file:///w/big.bin");
}

#[test]
fn a_user_message_chunk_of_an_image_or_a_link_is_a_chip() {
    let chunk = |c| {
        update(
            &CODEX,
            SessionUpdate::UserMessageChunk(ContentChunk::new(c)),
        )
    };
    let image = ContentBlock::Image(ImageContent::new("AA==", "image/png"));
    let chip = Update::Attached(vec![Chip::image("image/png")]);
    assert_eq!(chunk(image), Some(chip));
    let link = ContentBlock::ResourceLink(ResourceLink::new("a.bin", "file:///a.bin"));
    let chip = Chip {
        name: "a.bin".into(),
        kind: ChipKind::Link,
        saved: None,
    };
    assert_eq!(chunk(link), Some(Update::Attached(vec![chip])));
}

#[test]
fn a_replayed_resource_or_file_text_is_a_chip_and_a_file_uri_encodes_every_reserved_byte() {
    let chunk = |c| {
        update(
            &CODEX,
            SessionUpdate::UserMessageChunk(ContentChunk::new(c)),
        )
    };
    let path = Path::new("/w/a b#c?d%e.rs");
    assert_eq!(uri(path), "file:///w/a%20b%23c%3Fd%25e.rs");
    let text = TextResourceContents::new("x", uri(path));
    let resource = ContentBlock::Resource(EmbeddedResource::new(
        EmbeddedResourceResource::TextResourceContents(text),
    ));
    let chip = |kind| {
        Some(Update::Attached(vec![Chip {
            name: "a b#c?d%e.rs".into(),
            kind,
            saved: None,
        }]))
    };
    assert_eq!(chunk(resource), chip(ChipKind::Text));
    let part = Part::File {
        path: path.into(),
        text: None,
    };
    let as_text = ContentBlock::Text(TextContent::new(part.as_text().unwrap()));
    assert_eq!(chunk(as_text), chip(ChipKind::Link));
    let typed = ContentBlock::Text(TextContent::new("hello"));
    assert_eq!(chunk(typed), Some(Update::User("hello".into())));
}

#[test]
fn always_rule_requires_raw_input_and_names_the_tool() {
    let bare = Tool {
        kind: Some("edit".into()),
        title: Some("Write notes.txt".into()),
        input: None,
        ..Tool::default()
    };
    assert_eq!(always_rule(&bare), (None, None));

    let full = Tool {
        kind: Some("edit".into()),
        title: Some("Write notes.txt".into()),
        input: Some(json!({"file_path": "notes.txt"})),
        ..Tool::default()
    };
    let (key, always) = always_rule(&full);
    assert!(key.is_some());
    assert_eq!(
        always.as_deref(),
        Some("this exact Edit call with the same input in this session")
    );
}

#[test]
fn a_hung_start_fails_at_its_deadline_and_frees_the_slot_for_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let hang = dir.path().join("hang");
    std::fs::write(&hang, "").unwrap();
    let hung = || {
        let mut s = spec(dir.path());
        s.env.push(("FAKE_ACP_HANG".into(), hang.clone().into()));
        s
    };
    let acp = Acp::default();
    let short = detached_core::testutil::scaled(Duration::from_millis(500));
    let e = acp.live(&CODEX, hung(), short, None).err().unwrap();
    assert!(e.to_string().contains("did not start"), "{e}");
    std::fs::remove_file(&hang).unwrap();
    assert!(acp.live(&CODEX, hung(), wait(), None).is_ok());
}

#[test]
fn an_agent_that_dies_at_its_start_is_quoted() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(dir.path());
    spec.env.push(("FAKE_ACP_DIE".into(), "1".into()));
    let e = Acp::default()
        .live(&CODEX, spec, wait(), None)
        .err()
        .unwrap();
    let e = e.to_string();
    assert!(
        e.contains("code 3") && e.contains("no key in the keychain"),
        "{e}"
    );
    assert!(!e.contains("did not answer"), "{e}");
}

#[test]
fn a_request_the_agent_never_answers_fails_with_its_name() {
    let dir = tempfile::tempdir().unwrap();
    let (adapter, _rx, id) = start(dir.path());
    std::fs::write(dir.path().join("hold-config"), "").unwrap();
    let set = SetSessionConfigOptionRequest::new(
        id,
        "model",
        SessionConfigOptionValue::value_id("gpt-5.5-mini"),
    );
    let e = adapter.call(set, Duration::from_millis(300)).unwrap_err();
    assert!(
        e.to_string().contains("SetSessionConfigOptionRequest"),
        "{e}"
    );
}

#[test]
fn a_setting_the_agent_never_acknowledges_fails_and_the_prompt_goes_on() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    open.live.set_ms.store(300, Ordering::SeqCst);
    std::fs::write(sb.path("hold-config"), "").unwrap();
    let (tx, refused) = mpsc::channel();
    let setting = Setting::Model("gpt-5.5-mini".into());
    open.set_with_ack(setting, Some(Box::new(move |r| _ = tx.send(r))))
        .unwrap();
    open.prompt(&"say go".into()).unwrap();
    assert!(refused.recv_timeout(wait()).unwrap().is_err());
    assert_eq!(said(&rx), "go");
}

#[test]
fn a_prompt_goes_on_once_a_setting_is_given_up() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    open.live.set_ms.store(u64::MAX, Ordering::SeqCst);
    std::fs::write(sb.path("hold-config"), "").unwrap();
    let setting = Setting::Model("gpt-5.5-mini".into());
    open.set_with_ack(setting, Some(Box::new(|_| ()))).unwrap();
    open.prompt(&"say go".into()).unwrap();
    open.abandon_setting_ack();
    assert_eq!(said(&rx), "go");
}

#[test]
fn a_setting_for_an_agent_that_is_gone_answers_who_asked() {
    let (acp, sb) = (Acp::default(), codex());
    let (open, rx, _) = codex_chat(&acp, &sb);
    let demux = || open.live.demux.lock().unwrap();
    // The setting comes before the end of the agent is known.
    let state = demux().configs.remove(&open.id).unwrap();
    open.kill();
    closed(&rx);
    demux().configs.insert(open.id.clone(), state);
    let (tx, refused) = mpsc::channel();
    let setting = Setting::Model("gpt-5.5-mini".into());
    open.set_with_ack(setting, Some(Box::new(move |r| _ = tx.send(r))))
        .unwrap();
    assert!(refused.recv_timeout(wait()).unwrap().is_err());
}

#[test]
fn a_kill_ends_an_adapter_deaf_to_cancel_unless_another_session_runs_on_it() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (one, rx) = open_kind(&acp, &sb, None, Kind::Verifier);
    let (other, other_rx) = open_kind(&acp, &sb, None, Kind::Verifier);
    let pid = one.live.adapter.proc.pid();
    assert_eq!(pid, other.live.adapter.proc.pid());
    one.kill();
    closed(&rx);
    other.prompt(&"say still here".into()).unwrap();
    assert_eq!(said(&other_rx), "still here");

    std::fs::write(sb.path("deaf-cancel"), "").unwrap();
    other.prompt(&"stall".into()).unwrap();
    until(&other_rx, |e| {
        matches!(e, backend::Event::Update(Update::Tool(_))).then_some(())
    });
    other.cancel();
    other.kill();
    closed(&other_rx);
    assert!(!alive(pid));
    let (next, _rx) = open_kind(&acp, &sb, None, Kind::Verifier);
    assert_ne!(next.live.adapter.proc.pid(), pid);
}

#[test]
fn a_turn_failed_by_the_provider_s_overload_is_transient_and_a_bad_key_is_not() {
    let (acp, sb) = (Acp::default(), sandbox());
    let (s, rx) = open(&acp, &sb, None);
    let cause = |step: &str| {
        s.prompt(&step.into()).unwrap();
        until(&rx, |e| match e {
            backend::Event::Ended(Err(f), _) => Some(f.cause),
            _ => None,
        })
    };
    assert_eq!(
        cause("fail API Error: 529 Overloaded"),
        Some(backend::Cause::Transient)
    );
    assert_eq!(
        cause("fail Request timed out"),
        Some(backend::Cause::Transient)
    );
    assert_eq!(cause("fail Invalid API key"), None);
}

#[test]
fn antigravity_reports_limits_on_open_and_after_turn_and_enriches_quota_failure() {
    let (acp, sb) = (Acp::default(), antigravity());
    let home = sb.path("agy-home");
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    let (windows, before_turn) = until(&rx, |e| match e {
        backend::Event::Update(Update::Limits {
            windows,
            before_turn,
        }) => Some((windows, before_turn)),
        _ => None,
    });
    assert!(before_turn);
    let names: Vec<_> = windows.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["5h", "Week", "Claude and GPT models"]);
    assert!((windows[0].used - 31.0).abs() < 1e-6);

    let reset_ms = 4_070_908_800_000u64; // 2099-01-01T00:00:00Z
    std::fs::write(
        home.join("fake-usage.json"),
        json!({
            "status": "SUCCESS",
            "groups": [{
                "displayName": "Gemini Models",
                "buckets": [{
                    "bucketId": "gemini-5h",
                    "window": "5h",
                    "remainingFraction": 0.0,
                    "resetTime": "2099-01-01T00:00:00Z"
                }]
            }]
        })
        .to_string(),
    )
    .unwrap();
    open.prompt(&"fail RESOURCE_EXHAUSTED: quota exceeded".into())
        .unwrap();
    let mut saw_after = false;
    let cause = until(&rx, |e| match e {
        backend::Event::Update(Update::Limits {
            windows,
            before_turn: false,
        }) => {
            saw_after = windows.len() == 1 && windows[0].used == 100.0;
            None
        }
        backend::Event::Ended(Err(f), _) => Some(f.cause),
        _ => None,
    });
    assert!(saw_after);
    assert_eq!(cause, Some(Cause::RateLimited { resets: reset_ms }));

    // A transient post-turn error must not disable subsequent turns' usage fetches.
    std::fs::write(home.join("fake-no-limits"), "").unwrap();
    open.prompt(&"say transient".into()).unwrap();
    let mut saw_lacks = false;
    until(&rx, |e| match e {
        backend::Event::Update(Update::Lacks(Piece::Limits)) => {
            saw_lacks = true;
            None
        }
        backend::Event::Ended(Ok(_), _) => Some(()),
        _ => None,
    });
    assert!(!saw_lacks);
    std::fs::remove_file(home.join("fake-no-limits")).unwrap();
    open.prompt(&"say recovered".into()).unwrap();
    let mut recovered = false;
    until(&rx, |e| match e {
        backend::Event::Update(Update::Limits {
            before_turn: false, ..
        }) => {
            recovered = true;
            None
        }
        backend::Event::Ended(Ok(_), _) => Some(()),
        _ => None,
    });
    assert!(recovered);

    // Cancelling a turn skips the post-turn usage fetch.
    open.prompt(&"stall".into()).unwrap();
    until(&rx, |e| {
        matches!(e, backend::Event::Update(Update::Tool(ref t)) if t.id == "t-stall").then_some(())
    });
    open.cancel();
    let mut fetched_on_cancel = false;
    let stop = until(&rx, |e| match e {
        backend::Event::Update(Update::Limits {
            before_turn: false, ..
        }) => {
            fetched_on_cancel = true;
            None
        }
        backend::Event::Ended(Ok(turn), _) => Some(turn.stop),
        _ => None,
    });
    assert_eq!(stop, StopReason::Cancelled);
    assert!(!fetched_on_cancel);

    // An initial-open failure marks the shared adapter as lacking limits; a second session on it
    // gets `Lacks` immediately without re-spawning `agy usage --json`.
    std::fs::write(home.join("fake-no-limits"), "").unwrap();
    let (tx2, rx2) = mpsc::channel();
    let mut spec2 = Spec::new(&ANTIGRAVITY, &repo, Kind::Verifier);
    (spec2.trusted, spec2.mode) = (true, Mode::Full.as_str().into());
    let open2 = acp
        .start(&sb.state, &spec2, None, Box::new(move |e| _ = tx2.send(e)))
        .unwrap();
    until(&rx2, |e| {
        matches!(e, backend::Event::Update(Update::Lacks(Piece::Limits))).then_some(())
    });
    std::fs::remove_file(home.join("fake-no-limits")).unwrap();
    let (tx3, rx3) = mpsc::channel();
    let open3 = acp
        .start(&sb.state, &spec2, None, Box::new(move |e| _ = tx3.send(e)))
        .unwrap();
    assert!(Arc::ptr_eq(&open2.live, &open3.live));
    until(&rx3, |e| {
        matches!(e, backend::Event::Update(Update::Lacks(Piece::Limits))).then_some(())
    });
}

#[test]
fn turn_done_for_closed_session_does_not_leak_into_early() {
    let mut demux = Demux::new(&ANTIGRAVITY);
    demux.got(Event::TurnDone {
        id: "gone".into(),
        limits: Some(vec![Limit {
            name: "5h".into(),
            used: 20.0,
            resets: None,
            read_at: 1,
            of: vec![],
            disabled: false,
        }]),
        turn: Ok(Turn {
            stop: StopReason::EndTurn,
            tokens: None,
            cache_read: None,
            cache_write: None,
        }),
        config: TurnConfig::default(),
    });
    assert!(demux.early.is_empty());
}

#[test]
fn acp_plan_update_scopes_plan_id_per_turn() {
    let (acp, sb) = (Acp::default(), antigravity());
    let (tx, rx) = mpsc::channel();
    let mut spec = Spec::new(
        &ANTIGRAVITY,
        &sb.dir.path().display().to_string(),
        Kind::Chat,
    );
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();

    open.prompt(&"plan; plan done".into()).unwrap();
    let mut turn1 = vec![];
    until(&rx, |e| match e {
        backend::Event::Update(Update::Tool(t)) if t.kind.as_deref() == Some("plan") => {
            turn1.push(*t);
            None
        }
        backend::Event::Ended(Ok(_), _) => Some(()),
        _ => None,
    });
    assert_eq!(turn1.len(), 2);
    assert_eq!(turn1[0].id, "acp-plan-1");
    assert_eq!(turn1[0].title.as_deref(), Some("1/2 completed"));
    assert_eq!(turn1[0].status.as_deref(), Some("in_progress"));
    assert_eq!(turn1[0].output_text(), "[x] Inspect code\n[~] Write tests");
    assert_eq!(turn1[1].id, "acp-plan-1");
    assert_eq!(turn1[1].title.as_deref(), Some("2/2 completed"));
    assert_eq!(turn1[1].status.as_deref(), Some("completed"));

    open.prompt(&"plan Next step; plan done".into()).unwrap();
    let mut turn2 = vec![];
    until(&rx, |e| match e {
        backend::Event::Update(Update::Tool(t)) if t.kind.as_deref() == Some("plan") => {
            turn2.push(*t);
            None
        }
        backend::Event::Ended(Ok(_), _) => Some(()),
        _ => None,
    });
    assert_eq!(turn2.len(), 2);
    assert_eq!(turn2[0].id, "acp-plan-2");
    assert_eq!(turn2[0].title.as_deref(), Some("0/1 completed"));
    assert_eq!(turn2[0].output_text(), "[~] Next step");
    assert_eq!(turn2[1].id, "acp-plan-2");
    assert_eq!(turn2[1].title.as_deref(), Some("2/2 completed"));
}

#[test]
fn antigravity_emits_turn_usage_with_thought_tokens_before_after_turn_limits() {
    let (acp, sb) = (Acp::default(), antigravity());
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    until(&rx, |e| {
        matches!(
            e,
            backend::Event::Update(Update::Limits {
                before_turn: true,
                ..
            })
        )
        .then_some(())
    });

    open.prompt(&"think-tokens 40; say reasoned".into())
        .unwrap();
    let mut order = Vec::new();
    let mut turn_tokens = None;
    let end_tokens = until(&rx, |e| match e {
        backend::Event::Update(Update::TurnUsage { tokens, cost, .. }) => {
            assert_eq!(cost, None);
            turn_tokens = tokens;
            order.push("turn_usage");
            None
        }
        backend::Event::Update(Update::Limits {
            before_turn: false, ..
        }) => {
            order.push("limits");
            None
        }
        backend::Event::Ended(Ok(turn), _) => {
            order.push("ended");
            Some(turn.tokens)
        }
        _ => None,
    });
    assert_eq!(turn_tokens, Some((100, 50)));
    assert_eq!(end_tokens, Some((100, 50)));
    assert_eq!(order, ["turn_usage", "limits", "ended"]);
}

#[test]
fn antigravity_form_elicitation_maps_structured_questions_and_declines_non_form() {
    use std::collections::BTreeMap;

    let (acp, sb) = (Acp::default(), antigravity());
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    until(&rx, |e| {
        matches!(e, backend::Event::Opened(_)).then_some(())
    });

    open.prompt(&"elicit".into()).unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        backend::Event::Ask(ask, reply) => Some((ask, reply)),
        _ => None,
    });
    assert!(ask.key.is_none());
    assert!(ask.always.is_none());
    assert_eq!(ask.tool.id, "t-elicit");
    assert_eq!(ask.questions.len(), 2);
    assert_eq!(ask.questions[0].question, "Which database?");
    assert_eq!(ask.questions[0].header, "Database");
    assert!(!ask.questions[0].multi);
    assert_eq!(ask.questions[0].options[0].label, "PostgreSQL");
    assert_eq!(ask.questions[0].options[0].description, "Relational");
    assert_eq!(ask.questions[1].question, "Which features?");
    assert_eq!(ask.questions[1].header, "Features");
    assert!(ask.questions[1].multi);
    reply.send(Answer::Answers(BTreeMap::from([
        ("Which database?".into(), "PostgreSQL".into()),
        ("Which features?".into(), "Metrics, Tracing".into()),
    ])));
    let out = said(&rx);
    let resp: Value = serde_json::from_str(out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(
        resp,
        json!({"action": "accept", "content": {"a_db": "pg", "b_features": ["metrics", "tracing"]}})
    );

    open.prompt(&"elicit".into()).unwrap();
    let reply = until(&rx, |e| match e {
        backend::Event::Ask(_, reply) => Some(reply),
        _ => None,
    });
    reply.send(Answer::Answers(BTreeMap::from([
        ("Which database?".into(), "DuckDB".into()),
        ("Which features?".into(), "Metrics, Alerts".into()),
    ])));
    let out = said(&rx);
    let resp: Value = serde_json::from_str(out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(
        resp,
        json!({"action": "accept", "content": {"a_db": "DuckDB", "b_features": ["metrics", "Alerts"]}})
    );

    open.prompt(&"elicit".into()).unwrap();
    let reply = until(&rx, |e| match e {
        backend::Event::Ask(_, reply) => Some(reply),
        _ => None,
    });
    reply.send(Answer::Reject);
    let out = said(&rx);
    let resp: Value = serde_json::from_str(out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(resp, json!({"action": "decline"}));

    open.prompt(&"elicit-types".into()).unwrap();
    let (ask, reply) = until(&rx, |e| match e {
        backend::Event::Ask(ask, reply) => Some((ask, reply)),
        _ => None,
    });
    assert_eq!(ask.questions.len(), 4);
    assert_eq!(ask.questions[0].options.len(), 2);
    assert!(ask.questions[1].options.is_empty());
    reply.send(Answer::Answers(BTreeMap::from([
        ("Enable strict mode?".into(), "Yes".into()),
        ("How many retries?".into(), "3".into()),
        ("Sample rate?".into(), "0.25".into()),
        ("Any note?".into(), "hello".into()),
    ])));
    let out = said(&rx);
    let resp: Value = serde_json::from_str(out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(
        resp,
        json!({"action": "accept", "content": {"a_flag": true, "b_count": 3, "c_rate": 0.25, "d_note": "hello"}})
    );

    open.prompt(&"elicit-types".into()).unwrap();
    let reply = until(&rx, |e| match e {
        backend::Event::Ask(_, reply) => Some(reply),
        _ => None,
    });
    reply.send(Answer::Answers(BTreeMap::from([
        ("Enable strict mode?".into(), "No".into()),
        ("How many retries?".into(), "not-a-number".into()),
        ("Sample rate?".into(), "1.0".into()),
        ("Any note?".into(), "x".into()),
    ])));
    let out = said(&rx);
    let resp: Value = serde_json::from_str(out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(resp, json!({"action": "decline"}));

    open.prompt(&"elicit-url".into()).unwrap();
    let mut asked = false;
    let mut text_out = String::new();
    until(&rx, |e| match e {
        backend::Event::Ask(..) => {
            asked = true;
            None
        }
        backend::Event::Update(Update::Text(t)) => {
            text_out.push_str(&t);
            None
        }
        backend::Event::Ended(..) => Some(()),
        _ => None,
    });
    assert!(!asked, "URL elicitations are declined without prompting");
    let resp: Value = serde_json::from_str(text_out.strip_prefix("elicit ").unwrap()).unwrap();
    assert_eq!(resp, json!({"action": "decline"}));
}

#[test]
fn elicitation_disambiguates_duplicate_descriptions_and_preserves_commas_in_labels() {
    use std::collections::BTreeMap;

    use agent_client_protocol::v1::schema::{
        CreateElicitationRequest, ElicitationAction, ElicitationContentValue, ElicitationFormMode,
        ElicitationSchema, ElicitationSessionScope, EnumOption, MultiSelectPropertySchema,
        StringPropertySchema,
    };

    let empty = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("s1"), ElicitationSchema::new()),
        "Empty",
    );
    assert!(elicitation::parse(&ANTIGRAVITY, empty).is_none());

    let schema = ElicitationSchema::new()
        .property(
            "a",
            StringPropertySchema::new().description("Pick one"),
            true,
        )
        .property(
            "b",
            StringPropertySchema::new().description("Pick one (c)"),
            true,
        )
        .property(
            "c",
            StringPropertySchema::new().description("Pick one"),
            true,
        )
        .property(
            "d",
            MultiSelectPropertySchema::titled(vec![
                EnumOption::new("ab", "Alpha, Beta"),
                EnumOption::new("g", "Gamma"),
            ])
            .description("Groups"),
            true,
        )
        .property(
            "e",
            MultiSelectPropertySchema::new(vec!["Alpha, Beta".into(), "Gamma".into()])
                .description("Plain groups"),
            true,
        );
    let req = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("s1"), schema),
        "Choose",
    );
    let (sid, ask, form) = elicitation::parse(&ANTIGRAVITY, req).unwrap();
    assert_eq!(sid, "s1");
    let qs: Vec<&str> = ask.questions.iter().map(|q| q.question.as_str()).collect();
    assert_eq!(
        qs,
        [
            "Pick one",
            "Pick one (c)",
            "Pick one (c) #2",
            "Groups",
            "Plain groups"
        ]
    );

    let resp = elicitation::respond(
        &form,
        Answer::Answers(BTreeMap::from([
            ("Pick one".into(), "x".into()),
            ("Pick one (c)".into(), "y".into()),
            ("Pick one (c) #2".into(), "z".into()),
            ("Groups".into(), "Alpha, Beta, Gamma".into()),
            ("Plain groups".into(), "Alpha, Beta, Gamma".into()),
        ])),
    );
    let ElicitationAction::Accept(accept) = resp.action else {
        panic!("expected accept");
    };
    let content = accept.content.unwrap();
    assert_eq!(
        content.get("a"),
        Some(&ElicitationContentValue::String("x".into()))
    );
    assert_eq!(
        content.get("b"),
        Some(&ElicitationContentValue::String("y".into()))
    );
    assert_eq!(
        content.get("c"),
        Some(&ElicitationContentValue::String("z".into()))
    );
    assert_eq!(
        content.get("d"),
        Some(&ElicitationContentValue::StringArray(vec![
            "ab".into(),
            "g".into()
        ]))
    );
    assert_eq!(
        content.get("e"),
        Some(&ElicitationContentValue::StringArray(vec![
            "Alpha, Beta".into(),
            "Gamma".into()
        ]))
    );
}

#[test]
fn elicitation_validates_boolean_answers() {
    use std::collections::BTreeMap;

    use agent_client_protocol::v1::schema::{
        BooleanPropertySchema, CreateElicitationRequest, ElicitationAction,
        ElicitationContentValue, ElicitationFormMode, ElicitationSchema, ElicitationSessionScope,
    };

    let schema = ElicitationSchema::new().property(
        "flag",
        BooleanPropertySchema::new().description("Enable?"),
        true,
    );
    let req = CreateElicitationRequest::new(
        ElicitationFormMode::new(ElicitationSessionScope::new("s1"), schema),
        "Confirm",
    );
    let (_, _, form) = elicitation::parse(&ANTIGRAVITY, req).unwrap();

    for (raw, want) in [
        ("Yes", true),
        ("true", true),
        ("1", true),
        ("No", false),
        ("FALSE", false),
        ("0", false),
    ] {
        let resp = elicitation::respond(
            &form,
            Answer::Answers(BTreeMap::from([("Enable?".into(), raw.into())])),
        );
        let ElicitationAction::Accept(accept) = resp.action else {
            panic!("expected accept for {raw}");
        };
        assert_eq!(
            accept.content.unwrap().get("flag"),
            Some(&ElicitationContentValue::Boolean(want)),
            "for {raw}"
        );
    }

    for bad in ["maybe", "y", "n", ""] {
        let resp = elicitation::respond(
            &form,
            Answer::Answers(BTreeMap::from([("Enable?".into(), bad.into())])),
        );
        assert!(
            matches!(resp.action, ElicitationAction::Decline),
            "expected decline for {bad:?}"
        );
    }
}

#[test]
fn antigravity_forwards_active_detached_skills_in_staged_dir_and_cleans_up_on_drop() {
    use detached_core::skills::{PluginSource, Skill, Skills, Source};
    use detached_core::store::{Kind as StoreKind, RepoStore};

    let (acp, sb) = (Acp::default(), antigravity());
    let claude_dir = sb.path("claude-config");
    std::fs::create_dir_all(&claude_dir).unwrap();
    {
        let mut env = sb.state.env.write().unwrap();
        env.vars.retain(|(k, _)| k != "CLAUDE_CONFIG_DIR");
        env.vars
            .push(("CLAUDE_CONFIG_DIR".into(), claude_dir.display().to_string()));
    }
    let repo_path = sb.clone_pair("main");
    let repo = repo_path.display().to_string();
    let local_files = [(
        "SKILL.md".into(),
        b"---\ndescription: Local workflow\n---\nRun local checks.".to_vec(),
    )]
    .into();
    RepoStore::open(&sb.state, &repo_path)
        .unwrap()
        .write(&sb.state, StoreKind::Skills, "local-s", &local_files)
        .unwrap();
    let mut loaded = Skills::load(&sb.state, Some(&repo)).unwrap().all;
    assert!(
        loaded
            .iter()
            .any(|s| s.name == "local-s" && s.source == Source::Local && s.loads())
    );

    let write_skill = |rel: &str, body: &str| {
        let dir = sb.path(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), body).unwrap();
        dir
    };
    let make = |name: &str,
                source: Source,
                path: PathBuf,
                desc: Option<&str>,
                hash: Option<&str>,
                trusted: bool,
                disabled: bool| Skill {
        name: name.into(),
        source,
        repo: None,
        plugin: (source == Source::Plugin).then(|| PluginSource {
            id: "ext".into(),
            name: "Ext".into(),
        }),
        path,
        description: desc.map(String::from),
        hash: hash.map(String::from),
        trusted,
        disabled,
        error: None,
        overridden: None,
    };
    loaded.extend([
        make(
            "shared-bad",
            Source::Shared,
            write_skill("extra/shared-bad", "Tampered."),
            Some("Tampered"),
            Some("0000"),
            true,
            false,
        ),
        make(
            "plug-s",
            Source::Plugin,
            write_skill("extra/plug-s", "Plugin skill."),
            Some("Plugin helper"),
            None,
            true,
            false,
        ),
        make(
            "user-s",
            Source::User,
            write_skill("extra/user-s", "User skill."),
            Some("User note"),
            None,
            true,
            false,
        ),
        make(
            "agents-s",
            Source::Agents,
            write_skill("extra/agents-s", "Native skill."),
            Some("Native"),
            None,
            true,
            false,
        ),
        make(
            "untrusted-s",
            Source::Local,
            write_skill("extra/untrusted-s", "Untrusted."),
            None,
            None,
            false,
            false,
        ),
        make(
            "disabled-s",
            Source::Local,
            write_skill("extra/disabled-s", "Disabled."),
            None,
            None,
            true,
            true,
        ),
    ]);

    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    spec.skills = loaded.clone();
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    open.prompt(&"params".into()).unwrap();
    let params: Value = serde_json::from_str(&said(&rx)).unwrap();
    let dirs: Vec<&str> = params["additionalDirectories"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let staged = dirs
        .iter()
        .map(Path::new)
        .find(|d| d.components().any(|c| c.as_os_str() == "acp-skills"))
        .expect("staged skills dir in additionalDirectories")
        .to_path_buf();
    assert!(staged.join("local-s/SKILL.md").is_file());
    assert!(staged.join("plug-s/SKILL.md").is_file());
    assert!(staged.join("user-s/SKILL.md").is_file());
    assert!(!staged.join("shared-bad").exists());
    assert!(!staged.join("agents-s").exists());
    assert!(!staged.join("untrusted-s").exists());
    assert!(!staged.join("disabled-s").exists());
    let prompt = params["_meta"]["antigravity"]["systemPrompt"]["append"]
        .as_str()
        .unwrap();
    for want in [
        "local-s (",
        ": Local workflow",
        "plug-s (",
        ": Plugin helper",
        "user-s (",
        ": User note",
    ] {
        assert!(prompt.contains(want), "missing {want} in {prompt}");
    }
    for skip in ["shared-bad", "agents-s", "untrusted-s", "disabled-s"] {
        assert!(!prompt.contains(skip), "unexpected {skip} in {prompt}");
    }
    drop(open);
    assert!(!staged.exists(), "staged dir is removed on session drop");

    let mut verifier = Spec::new(&ANTIGRAVITY, &repo, Kind::Verifier);
    verifier.skills = loaded.clone();
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(
            &sb.state,
            &verifier,
            None,
            Box::new(move |e| _ = tx.send(e)),
        )
        .unwrap();
    open.prompt(&"params".into()).unwrap();
    let params: Value = serde_json::from_str(&said(&rx)).unwrap();
    let prompt = params["_meta"]["antigravity"]["systemPrompt"]["append"]
        .as_str()
        .unwrap();
    assert!(prompt.contains("user-s ("), "{prompt}");
    for skip in ["local-s", "plug-s", "agents-s"] {
        assert!(!prompt.contains(skip), "verifier saw {skip}: {prompt}");
    }
    drop(open);

    for kind in [Kind::Untrusted, Kind::Draft] {
        let mut isolated = Spec::new(&ANTIGRAVITY, &repo, kind);
        isolated.skills = loaded.clone();
        let (tx, rx) = mpsc::channel();
        let open = acp
            .start(
                &sb.state,
                &isolated,
                None,
                Box::new(move |e| _ = tx.send(e)),
            )
            .unwrap();
        open.prompt(&"params".into()).unwrap();
        let params: Value = serde_json::from_str(&said(&rx)).unwrap();
        assert!(params["_meta"]["antigravity"]["systemPrompt"].is_null());
        assert!(params["additionalDirectories"].is_null());
    }
}

#[test]
fn antigravity_model_switch_updates_thought_level_options_dynamically() {
    let (acp, sb) = (Acp::default(), antigravity());
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let (tx, rx) = mpsc::channel();
    let open = acp
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    let opened = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    let effort = opened.config.iter().find(|c| c.id == "effort").unwrap();
    assert_eq!(effort.values, ["low", "medium", "high", "xhigh"]);

    open.set(Setting::Effort("xhigh".into())).unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Update(Update::Config(c)) => Some(c),
        _ => None,
    });
    assert_eq!(option(&config, "effort"), "xhigh");

    open.set(Setting::Model("gemini-3.8-flash".into())).unwrap();
    let config = until(&rx, |e| match e {
        backend::Event::Update(Update::Config(c)) => Some(c),
        _ => None,
    });
    assert_eq!(option(&config, "model"), "gemini-3.8-flash");
    let effort = config.iter().find(|c| c.id == "effort").unwrap();
    assert_eq!(effort.value, "high");
    assert_eq!(effort.values, ["low", "medium", "high"]);
    assert!(open.set(Setting::Effort("xhigh".into())).is_err());

    let mut preset = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (preset.trusted, preset.mode, preset.validate_choices) =
        (true, Mode::Auto.as_str().into(), true);
    preset.model = Some("gemini-3.8-flash".into());
    preset.effort = Some("xhigh".into());
    let (tx2, rx2) = mpsc::channel();
    let _open2 = acp
        .start(&sb.state, &preset, None, Box::new(move |e| _ = tx2.send(e)))
        .unwrap();
    let opened2 = until(&rx2, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert_eq!(option(&opened2.config, "model"), "gemini-3.8-flash");
    assert_eq!(option(&opened2.config, "effort"), "high");
}

#[test]
fn settings_told_before_a_session_is_open_do_not_undo_those_it_opened_with() {
    let mode = |mode: &str| Event::Update("s".into(), Update::Mode(mode.into()));
    let mut demux = Demux::new(&ANTIGRAVITY);
    demux.got(mode("ask"));
    demux.got(Event::Update("s".into(), Update::Text("replayed".into())));
    let (tx, rx) = mpsc::channel();
    let opened = Opened {
        id: "s".into(),
        config: vec![Config {
            id: "mode".into(),
            value: "full".into(),
            values: vec![],
        }],
        ..Opened::default()
    };
    let sink = Box::new(move |e| _ = tx.send(e));
    demux.open(Some((opened, Default::default())), None, true, sink);
    let next = || rx.try_recv().unwrap();
    assert!(matches!(next(), backend::Event::Opened(_)));
    assert!(matches!(next(), backend::Event::Update(Update::Text(_))));
    assert!(rx.try_recv().is_err());
    demux.got(mode("ask"));
    let now = rx.try_recv().unwrap();
    let full = detached_core::backend::Mode::Full.as_str();
    assert!(matches!(now, backend::Event::Update(Update::Mode(m)) if m == full));
}

#[test]
fn missing_adapter_names_installed_agents_page() {
    let sb = Sandbox::new();
    let fake = testutil::fake().display().to_string();
    let config = adapters::Config {
        cli: [(CODEX.id.into(), fake)].into(),
        codex: true,
        codex_acp: true,
        ..adapters::Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let repo = sb.dir.path().display().to_string();
    let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
    spec.trusted = true;
    let err = Acp::default()
        .start(&sb.state, &spec, None, Box::new(|_| {}))
        .err()
        .expect("missing adapter must fail")
        .to_string();
    assert!(err.contains("Installed agents"), "{err}");
    assert!(!err.contains("the Agents page"), "{err}");
}

#[test]
fn acp_below_the_floor_or_blocked_warns_a_chat_and_refuses_a_participant() {
    use detached_core::adapters::CliRule;
    use detached_core::adapters::testutil::Fixture;

    let rule = |cli: &str, min: &str, blocked: &[&str]| CliRule {
        name: cli.into(),
        min_cli: Some(min.parse().unwrap()),
        blocked_cli: blocked.iter().map(|v| v.parse().unwrap()).collect(),
    };

    let sb = antigravity();
    let repo = sb.dir.path().display().to_string();
    let catalog = Fixture::new();
    catalog.publish_cli(1, &[rule(ANTIGRAVITY.cli, "2.1.500", &[])]);
    adapters::fetch(&catalog.url(), &catalog.key, &sb.state.data_dir).unwrap();
    let mut spec = Spec::new(&ANTIGRAVITY, &repo, Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let (tx, rx) = mpsc::channel();
    let open = Acp::default()
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    let opened = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    let note = opened.note.unwrap();
    assert!(
        note.contains("2.1.500 or newer")
            && note.contains("2.1.400")
            && note.contains("Installed agents"),
        "{note}"
    );
    drop(open);
    let verifier = Spec::new(&ANTIGRAVITY, &repo, Kind::Verifier);
    let err = Acp::default()
        .start(&sb.state, &verifier, None, Box::new(|_| {}))
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("2.1.500 or newer"), "{err}");

    let sb = sandbox();
    let repo = sb.dir.path().display().to_string();
    catalog.publish_cli(2, &[rule(CODEX.cli, "2.1.300", &["2.1.400"])]);
    adapters::fetch(&catalog.url(), &catalog.key, &sb.state.data_dir).unwrap();
    let mut spec = Spec::new(&CODEX, &repo, Kind::Chat);
    spec.trusted = true;
    let (tx, rx) = mpsc::channel();
    let open = Acp::default()
        .start(&sb.state, &spec, None, Box::new(move |e| _ = tx.send(e)))
        .unwrap();
    let opened = until(&rx, |e| match e {
        backend::Event::Opened(o) => Some(o),
        _ => None,
    });
    assert!(opened.note.is_some_and(|n| n.contains("2.1.400")));
    drop(open);
    let verifier = Spec::new(&CODEX, &repo, Kind::Verifier);
    let err = Acp::default()
        .start(&sb.state, &verifier, None, Box::new(|_| {}))
        .err()
        .unwrap()
        .to_string();
    assert!(err.contains("blocked"), "{err}");
}
