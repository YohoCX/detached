//! The host's tools over Streamable HTTP on 127.0.0.1: one listener, a path per session with a
//! random secret. The path's first `initialize` binds it to the `Mcp-Session-Id` it answers with;
//! a second one ends the session.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use crate::backend::{Tools, random};
use crate::error::{Error, Result};
use serde_json::Value;

const MAX_BODY: usize = 8 << 20;
const MAX_HEADER_LINE: usize = 8 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(15);

type Routes = Arc<Mutex<HashMap<String, Entry>>>;

#[derive(Default)]
struct SseState {
    closed: bool,
    pending: Option<Value>,
    streams: Vec<(u64, mpsc::Sender<Value>)>,
    next: u64,
}

#[derive(Default)]
struct SseHub {
    state: Mutex<SseState>,
}

impl SseHub {
    fn broadcast(&self, note: Value) {
        let mut s = self.state.lock().unwrap();
        if s.closed {
            return;
        }
        s.streams.retain(|(_, tx)| tx.send(note.clone()).is_ok());
        if s.streams.is_empty() {
            s.pending = Some(note);
        }
    }

    fn clear_pending(&self) {
        self.state.lock().unwrap().pending = None;
    }

    fn attach(&self) -> Option<(u64, Option<Value>, mpsc::Receiver<Value>)> {
        let mut s = self.state.lock().unwrap();
        if s.closed {
            return None;
        }
        let pending = s.pending.take();
        let (tx, rx) = mpsc::channel();
        let id = s.next;
        s.next += 1;
        s.streams.push((id, tx));
        Some((id, pending, rx))
    }

    fn detach(&self, id: u64, undelivered: Option<Value>) {
        let mut s = self.state.lock().unwrap();
        s.streams.retain(|(i, _)| *i != id);
        if !s.closed
            && s.streams.is_empty()
            && s.pending.is_none()
            && let Some(note) = undelivered
        {
            s.pending = Some(note);
        }
    }

    fn close(&self) {
        let mut s = self.state.lock().unwrap();
        s.closed = true;
        s.pending = None;
        s.streams.clear();
    }
}

struct Entry {
    tools: Tools,
    ended: Arc<AtomicBool>,
    session: Option<String>,
    breach: Option<Box<dyn FnOnce() + Send>>,
    sse: Arc<SseHub>,
    _sub: Option<super::Subscription>,
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.ended.store(true, Ordering::SeqCst);
        self.sse.close();
    }
}

struct Server {
    port: u16,
    routes: Routes,
    _own: crate::os::ports::OwnPort,
}

static SERVER: LazyLock<std::io::Result<Server>> = LazyLock::new(|| {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let port = listener.local_addr()?.port();
    let own = crate::os::ports::register_own(port);
    let routes = Routes::default();
    let all = routes.clone();
    thread::Builder::new()
        .name("host-tools".into())
        .spawn(move || {
            for c in listener.incoming().flatten() {
                let all = all.clone();
                thread::spawn(move || serve(c, port, &all, IO_TIMEOUT));
            }
        })?;
    Ok(Server {
        port,
        routes,
        _own: own,
    })
});

/// A session's path; dropped, it is refused.
pub struct Route {
    pub url: String,
    secret: String,
}

impl Route {
    /// A new path to `tools`; `breach` runs if a second client initializes it.
    pub fn new(tools: Tools, breach: impl FnOnce() + Send + 'static) -> Result<Route> {
        let s = SERVER
            .as_ref()
            .map_err(|e| Error::Other(format!("No port for the host's tools: {e}")))?;
        let secret = random();
        let sse = Arc::new(SseHub::default());
        let hub = sse.clone();
        let _sub = super::subscribe(&tools, move |note| hub.broadcast(note));
        let entry = Entry {
            tools,
            ended: Arc::new(AtomicBool::new(false)),
            session: None,
            breach: Some(Box::new(breach)),
            sse,
            _sub,
        };
        s.routes.lock().unwrap().insert(secret.clone(), entry);
        let url = format!("http://127.0.0.1:{}/mcp/{secret}", s.port);
        Ok(Route { url, secret })
    }

    /// Whether a breach took the path.
    pub fn breached(&self) -> bool {
        let s = SERVER.as_ref().ok();
        s.is_none_or(|s| !s.routes.lock().unwrap().contains_key(&self.secret))
    }
}

impl Drop for Route {
    fn drop(&mut self) {
        if let Ok(s) = SERVER.as_ref() {
            let entry = s.routes.lock().unwrap().remove(&self.secret);
            drop(entry);
        }
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        let h = self
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name));
        h.map(|(_, v)| v.as_str())
    }

    fn accepts_sse(&self) -> bool {
        self.header("accept")
            .is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"))
    }
}

/// One connection's requests, kept alive until the client closes it.
fn serve(c: TcpStream, port: u16, routes: &Routes, timeout: Duration) {
    if c.set_read_timeout(Some(timeout)).is_err() || c.set_write_timeout(Some(timeout)).is_err() {
        return;
    }
    // No `try_clone`: on Windows the clone is inheritable, so a child spawned meanwhile keeps the
    // connection open and resets it when it exits.
    let mut r = BufReader::new(&c);
    while let Some(q) = read(&mut r) {
        if q.method == "GET" && q.accepts_sse() {
            match open_sse(&q, port, routes) {
                Ok(sse) => {
                    stream_sse(&c, sse);
                    return;
                }
                Err(status) => {
                    let head = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n");
                    if (&c).write_all(head.as_bytes()).is_err() {
                        return;
                    }
                    continue;
                }
            }
        }
        let (status, session, body) = answer(&q, port, routes);
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n", body.len());
        if !body.is_empty() {
            head.push_str("Content-Type: application/json\r\n");
        }
        if let Some(id) = session {
            head.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
        }
        if (&c)
            .write_all(format!("{head}\r\n{body}").as_bytes())
            .is_err()
        {
            return;
        }
    }
}

fn open_sse(
    q: &Request,
    port: u16,
    routes: &Routes,
) -> std::result::Result<Arc<SseHub>, &'static str> {
    if q.header("origin").is_some() || q.header("host") != Some(&format!("127.0.0.1:{port}")) {
        return Err("403 Forbidden");
    }
    let Some(secret) = q.path.strip_prefix("/mcp/") else {
        return Err("404 Not Found");
    };
    let all = routes.lock().unwrap();
    let Some(entry) = all.get(secret) else {
        return Err("404 Not Found");
    };
    if q.header("mcp-session-id")
        .is_none_or(|id| entry.session.as_deref() != Some(id))
    {
        return Err("404 Not Found");
    }
    Ok(entry.sse.clone())
}

fn stream_sse(mut c: &TcpStream, sse: Arc<SseHub>) {
    let Some((id, pending, rx)) = sse.attach() else {
        let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
    if c.write_all(head.as_bytes()).is_err() || c.flush().is_err() {
        sse.detach(id, pending);
        return;
    }
    let write_note = |c: &mut &TcpStream, note: &Value| {
        let frame = format!("event: message\ndata: {note}\n\n");
        c.write_all(frame.as_bytes()).is_ok() && c.flush().is_ok()
    };
    if let Some(note) = pending
        && !write_note(&mut c, &note)
    {
        sse.detach(id, Some(note));
        return;
    }
    while let Ok(note) = rx.recv() {
        if !write_note(&mut c, &note) {
            sse.detach(id, Some(note));
            return;
        }
    }
    sse.detach(id, None);
}

fn read_line_capped(r: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    let n = r
        .take(MAX_HEADER_LINE as u64 + 1)
        .read_line(&mut line)
        .ok()?;
    if n == 0 || n > MAX_HEADER_LINE || !line.ends_with('\n') {
        return None;
    }
    Some(line)
}

fn read(r: &mut impl BufRead) -> Option<Request> {
    let line = read_line_capped(r)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut headers = vec![];
    loop {
        let line = read_line_capped(r)?;
        let Some((k, v)) = line.trim_end().split_once(':') else {
            break;
        };
        headers.push((k.trim().to_string(), v.trim().to_string()));
        if headers.len() > 100 {
            return None;
        }
    }
    let mut q = Request {
        method,
        path,
        headers,
        body: vec![],
    };
    let len: usize = q
        .header("content-length")
        .map_or(Some(0), |l| l.parse().ok())?;
    if len > MAX_BODY || q.header("transfer-encoding").is_some() {
        return None;
    }
    q.body.resize(len, 0);
    r.read_exact(&mut q.body).ok()?;
    Some(q)
}

/// The status, the session id to send, and the body.
fn answer(
    q: &Request,
    port: u16,
    routes: &Routes,
) -> (&'static str, Option<String>, Option<Value>) {
    const REFUSED: &str = "404 Not Found";
    // A page in a browser could reach this port through DNS rebinding; it cannot drop these.
    if q.header("origin").is_some() || q.header("host") != Some(&format!("127.0.0.1:{port}")) {
        return ("403 Forbidden", None, None);
    }
    if q.method != "POST" {
        return ("405 Method Not Allowed", None, None);
    }
    let Some(secret) = q.path.strip_prefix("/mcp/") else {
        return (REFUSED, None, None);
    };
    let Ok(m) = serde_json::from_slice::<Value>(&q.body) else {
        return ("400 Bad Request", None, None);
    };
    let mut all = routes.lock().unwrap();
    let Some(entry) = all.get_mut(secret) else {
        return (REFUSED, None, None);
    };
    let mut session = None;
    if m["method"] == "initialize" {
        if entry.session.is_some() {
            let mut entry = all.remove(secret).unwrap();
            drop(all);
            entry.ended.store(true, Ordering::SeqCst);
            if let Some(breach) = entry.breach.take() {
                breach();
            }
            return (REFUSED, None, None);
        }
        session = Some(random());
        entry.session = session.clone();
    } else if entry.session.is_none() && m["method"] == "server/discover" {
        return (
            "200 OK",
            None,
            Some(serde_json::json!({
                "jsonrpc": "2.0",
                "id": m["id"],
                "error": {"code": -32601, "message": "Method not found"}
            })),
        );
    } else if q
        .header("mcp-session-id")
        .is_none_or(|id| entry.session.as_deref() != Some(id))
    {
        return (REFUSED, None, None);
    }
    if m["method"] == "tools/list" {
        entry.sse.clear_pending();
    }
    let (tools, ended) = (entry.tools.clone(), entry.ended.clone());
    drop(all);
    if m.get("method").is_none() || m.get("id").is_none() {
        return ("202 Accepted", session, None);
    }
    (
        "200 OK",
        session,
        Some(crate::backend::with_end(&ended, || tools(m))),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use serde_json::json;

    fn post(addr: &str, path: &str, sid: Option<&str>, body: &str) -> (String, Option<String>) {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(crate::testutil::scaled(Duration::from_secs(5))))
            .unwrap();
        let header = sid.map_or(String::new(), |id| format!("Mcp-Session-Id: {id}\r\n"));
        write!(
            c,
            "POST {path} HTTP/1.1\r\nHost: {addr}\r\n{header}Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut r = BufReader::new(c);
        let mut status = String::new();
        r.read_line(&mut status).unwrap();
        let mut session = None;
        loop {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            if line == "\r\n" || line.is_empty() {
                break;
            }
            if let Some((k, v)) = line.trim_end().split_once(':')
                && k.eq_ignore_ascii_case("mcp-session-id")
            {
                session = Some(v.trim().to_owned());
            }
        }
        (status, session)
    }

    #[test]
    fn sse_hub_restores_undelivered_note_only_when_no_active_streams_remain() {
        let hub = SseHub::default();
        let note = json!({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"});

        // Stale stream fails write: with no other streams active, note is retained as pending.
        let (id1, pending, rx1) = hub.attach().unwrap();
        assert!(pending.is_none());
        hub.broadcast(note.clone());
        let dropped_note = rx1.recv().unwrap();
        hub.detach(id1, Some(dropped_note));

        let (id2, pending, _rx2) = hub.attach().unwrap();
        assert_eq!(pending, Some(note.clone()));

        // When another stream is active, detaching a stale one does not duplicate into pending.
        let (id3, pending3, _rx3) = hub.attach().unwrap();
        assert!(pending3.is_none());
        hub.detach(id2, Some(note));
        let (id4, pending4, _rx4) = hub.attach().unwrap();
        assert!(pending4.is_none());
        hub.detach(id3, None);
        hub.detach(id4, None);
    }

    #[test]
    fn serve_times_out_silent_clients_and_caps_header_lines() {
        let big = "a".repeat(MAX_HEADER_LINE + 64);
        assert!(
            read(&mut BufReader::new(
                format!("POST /{big} HTTP/1.1\r\n\r\n").as_bytes()
            ))
            .is_none()
        );
        assert!(
            read(&mut BufReader::new(
                format!("POST /mcp/a HTTP/1.1\r\nX-Big: {big}\r\n\r\n").as_bytes()
            ))
            .is_none()
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Routes::default();
        let timeout = crate::testutil::scaled(Duration::from_millis(120));
        let limit = crate::testutil::scaled(Duration::from_secs(2));
        for payload in [
            None,
            Some("POST /mcp/a HTTP/1.1\r\nHost: ".to_owned()),
            Some(format!("POST /mcp/a HTTP/1.1\r\nX-Big: {big}\r\n\r\n")),
        ] {
            let mut client = TcpStream::connect(addr).unwrap();
            let (server, _) = listener.accept().unwrap();
            let started = Instant::now();
            let routes_c = routes.clone();
            let handle = thread::spawn(move || serve(server, addr.port(), &routes_c, timeout));
            if let Some(bytes) = payload {
                let _ = client.write_all(bytes.as_bytes());
                let _ = client.flush();
            }
            handle.join().unwrap();
            assert!(started.elapsed() < limit);
            drop(client);
        }
    }

    #[test]
    fn dropping_or_breaching_a_route_sets_call_ended_for_in_flight_tool_calls() {
        let limit = crate::testutil::scaled(Duration::from_secs(5));
        for breach in [false, true] {
            let (started_tx, started_rx) = mpsc::channel();
            let (done_tx, done_rx) = mpsc::channel();
            let tools: Tools = Arc::new(move |m| {
                if m["method"] == "initialize" {
                    return json!({"jsonrpc": "2.0", "id": m["id"], "result": {}});
                }
                assert!(!crate::backend::call_ended());
                let _ = started_tx.send(());
                crate::testutil::eventually(
                    "route end sets call_ended",
                    crate::backend::call_ended,
                );
                let _ = done_tx.send(());
                json!({"jsonrpc": "2.0", "id": m["id"], "result": {}})
            });
            let route = Route::new(tools, || {}).unwrap();
            let rest = route.url.trim_start_matches("http://").to_owned();
            let split = rest.find('/').unwrap();
            let (addr, path) = (rest[..split].to_owned(), rest[split..].to_owned());
            let (status, sid) = post(
                &addr,
                &path,
                None,
                r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#,
            );
            assert!(status.starts_with("HTTP/1.1 200"), "{status}");
            let sid = sid.expect("Mcp-Session-Id");

            let (c_addr, c_path, c_sid) = (addr.clone(), path.clone(), sid.clone());
            let handle = thread::spawn(move || {
                post(
                    &c_addr,
                    &c_path,
                    Some(&c_sid),
                    r#"{"jsonrpc":"2.0","id":2,"method":"tools/call"}"#,
                )
            });
            started_rx.recv_timeout(limit).unwrap();
            if breach {
                let (status, _) = post(
                    &addr,
                    &path,
                    None,
                    r#"{"jsonrpc":"2.0","id":3,"method":"initialize"}"#,
                );
                assert!(status.starts_with("HTTP/1.1 404"), "{status}");
                assert!(route.breached());
            } else {
                drop(route);
            }
            done_rx.recv_timeout(limit).unwrap();
            let (status, _) = handle.join().unwrap();
            assert!(status.starts_with("HTTP/1.1 200"), "{status}");
        }
        let flag = Arc::new(AtomicBool::new(true));
        assert!(crate::backend::with_end(&flag, crate::backend::call_ended));
        assert!(!crate::backend::call_ended());
    }
}
