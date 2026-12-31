//! Scripted Codex app-server for Detached's tests. The files `no-limits` and `refuse-clean` in its
//! home make it ignore `account/rateLimits/read` and refuse `thread/backgroundTerminals/clean`;
//! `crash-replay` ends it at `thread/turns/list`;
//! `ignore-interrupt` makes it deaf to `turn/interrupt`;
//! `fake-version` there is the version it reports.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
            let version = home.and_then(|h| fs::read_to_string(h.join("fake-version")).ok());
            return println!("codex-cli {}", version.as_deref().unwrap_or("0.166.0"));
        }
        Some("login") => return println!("Logged in using ChatGPT"),
        Some("--background") => {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            return;
        }
        _ => assert!(args.iter().any(|a| a == "app-server")),
    }
    let home = PathBuf::from(std::env::var_os("CODEX_HOME").expect("fake has its own home"));
    let mut fake = Fake {
        home,
        args,
        ..Fake::default()
    };
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(frame) = serde_json::from_str(&line) else {
            continue;
        };
        if !fake.home.as_os_str().is_empty() {
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open(fake.home.join("frames.jsonl"))
                .unwrap();
            writeln!(log, "{frame}").unwrap();
        }
        fake.frame(&frame);
    }
    fake.clean();
}

#[derive(Default)]
struct Fake {
    home: PathBuf,
    args: Vec<String>,
    id: String,
    cwd: String,
    model: String,
    effort: String,
    sandbox: String,
    turns: Vec<Value>,
    turn: String,
    items: Vec<Value>,
    task: Option<Child>,
    server: Option<String>,
    ephemeral: bool,
    tokens: u64,
    steer_reply: Option<(Value, bool)>,
}

impl Fake {
    fn frame(&mut self, f: &Value) {
        let (id, p) = (&f["id"], &f["params"]);
        let result = match f["method"].as_str() {
            Some("initialize") => {
                assert_eq!(p["capabilities"]["experimentalApi"], true);
                json!({"userAgent": "fake-codex"})
            }
            Some("initialized") => return,
            Some("config/read") => self.config(p),
            Some("account/read") => json!({"account": {"type": "chatgpt", "planType": "pro"}}),
            Some("account/rateLimits/read") if self.home.join("no-limits").exists() => return,
            Some("account/rateLimits/read") => {
                let limited = self.turns.last().is_some_and(|t| t["status"] == "failed");
                let used = if limited { 100 } else { 12 + self.turns.len() };
                let body = json!({"rateLimits": {
                    "limitId": "codex", "primary": {"usedPercent": used, "windowDurationMins": 300, "resetsAt": 1800000000}
                }});
                let n = self.turns.len();
                let gate = self.home.join(format!("hold-limits-{n}"));
                let fail = self.home.join("fail-limits").exists();
                if gate.exists() {
                    let (id, done) = (id.clone(), self.home.join(format!("limits-{n}-sent")));
                    std::thread::spawn(move || {
                        wait_lock(&gate);
                        if fail {
                            error(&id, "limits failed");
                        } else {
                            reply(&id, body);
                        }
                        let _ = fs::write(done, "");
                    });
                    return;
                }
                if fail {
                    return error(id, "limits failed");
                }
                body
            }
            Some("model/list") => {
                if p["cursor"] == "more" {
                    json!({"data":[model("gpt-5.5", "GPT-5.5", false, &["low", "high", "xhigh"])]})
                } else {
                    json!({"data":[model("gpt-5.5-mini", "GPT-5.5 mini", true, &["low", "medium", "high"])],
                           "nextCursor":"more"})
                }
            }
            Some("thread/start" | "thread/resume") => self.open(p),
            Some("thread/settings/update") => {
                if self.home.join("ignore-setting").exists() {
                    return;
                }
                if self.home.join("refuse-setting").exists() {
                    return error(id, "setting refused");
                }
                self.configure(p);
                json!({})
            }
            Some("thread/turns/list") if self.home.join("crash-replay").exists() => {
                std::process::exit(9)
            }
            Some("thread/turns/list") => json!({"data": self.turns}),
            Some("thread/archive") => {
                let name = rollout(text(&p["threadId"]));
                let archived = self.home.join("archived_sessions");
                fs::create_dir_all(&archived).unwrap();
                fs::rename(self.home.join("sessions").join(&name), archived.join(name)).unwrap();
                json!({})
            }
            Some("turn/start") => {
                self.configure(p);
                self.prompt(id, &p["input"]);
                return;
            }
            Some("turn/steer") => {
                self.steer(id, p);
                return;
            }
            Some("turn/interrupt") if self.home.join("ignore-interrupt").exists() => return,
            Some("turn/interrupt") => {
                assert_eq!(p["turnId"], self.turn);
                reply(id, json!({}));
                self.end("interrupted", "");
                return;
            }
            Some("thread/backgroundTerminals/list") => {
                let mut tasks = vec![];
                if let Some(task) = &self.task {
                    tasks.push(json!({"itemId": "run", "processId": task.id().to_string(), "command": "fake background command"}));
                }
                json!({"data": tasks})
            }
            Some("thread/backgroundTerminals/terminate")
                if self.home.join("refuse-terminate").exists() =>
            {
                return error(id, "terminate refused");
            }
            Some("thread/backgroundTerminals/terminate") => {
                let process_id = p["processId"].as_str().and_then(|id| id.parse().ok());
                let terminated = self
                    .task
                    .as_ref()
                    .is_some_and(|t| process_id == Some(t.id()));
                if terminated {
                    self.clean();
                }
                json!({"terminated": terminated})
            }
            Some("thread/backgroundTerminals/clean") if self.home.join("refuse-clean").exists() => {
                return error(id, "clean refused");
            }
            Some("thread/backgroundTerminals/clean") => {
                self.clean();
                json!({})
            }
            None => {
                if id == "permission" {
                    let decision = text(&f["result"]["decision"]);
                    if decision != "cancel" {
                        self.end("completed", decision);
                    }
                } else if id == "question" {
                    let answer = text(&f["result"]["answers"]["color"]["answers"][0]);
                    self.end("completed", answer);
                }
                return;
            }
            _ => return error(id, "unknown method"),
        };
        reply(id, result);
        if f["method"] == "account/rateLimits/read"
            && let Some((id, accepted)) = self.steer_reply.take()
        {
            if accepted {
                reply(&id, json!({"turnId": self.turn}));
            } else {
                error(&id, "no matching active turn");
            }
        }
    }

    fn config(&self, p: &Value) -> Value {
        let own = self.home.join("config.toml");
        let project = Path::new(text(&p["cwd"])).join(".codex/config.toml");
        let mut servers = serde_json::Map::new();
        for file in [own, project] {
            if let Ok(text) = fs::read_to_string(file)
                && let Ok(config) = toml::from_str::<Value>(&text)
                && let Some(names) = config["mcp_servers"].as_object()
            {
                servers.extend(names.clone());
            }
        }
        json!({"config":{"model": "gpt-5.5-mini", "mcp_servers": servers}})
    }

    fn open(&mut self, p: &Value) -> Value {
        if self.home.join("crash-start").exists() {
            eprintln!("died opening its thread");
            std::process::exit(9);
        }
        self.id = p["threadId"].as_str().map_or_else(new_id, String::from);
        self.cwd = text(&p["cwd"]).into();
        self.model = "gpt-5.5-mini".into();
        self.effort = p["config"]["model_reasoning_effort"]
            .as_str()
            .unwrap_or("medium")
            .into();
        self.sandbox = text(&p["sandbox"]).into();
        self.ephemeral = p["ephemeral"] == true;
        self.configure(p);
        self.server = p["config"]["mcp_servers"]
            .as_object()
            .and_then(|m| m.values().find_map(|v| v["url"].as_str().map(String::from)));
        if p["threadId"].is_string() {
            let path = self.home.join(format!("{}.json", self.id));
            self.turns = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        }
        json!({
            "thread": {"id": self.id},
            "model": self.model,
            "reasoningEffort": self.effort,
            "approvalPolicy": p["approvalPolicy"],
            "approvalsReviewer": p["approvalsReviewer"],
            "sandbox": {"type": match self.sandbox.as_str() {
                "workspace-write" => "workspaceWrite",
                "danger-full-access" => "dangerFullAccess",
                _ => "readOnly",
            }},
            "activePermissionProfile": {"id": p["permissions"]},
        })
    }

    fn configure(&mut self, p: &Value) {
        if let Some(model) = p["model"].as_str() {
            self.model = model.into();
        }
        if let Some(effort) = p["effort"].as_str() {
            self.effort = effort.into();
        }
        if let Some(sandbox) = p["sandboxPolicy"]["type"].as_str() {
            self.sandbox = sandbox.into();
        }
    }

    fn prompt(&mut self, id: &Value, input: &Value) {
        self.turn = format!("turn-{}", self.turns.len() + 1);
        let run = format!("{}-run", self.turn);
        self.items = vec![json!({"type": "userMessage", "id": "user", "content": input})];
        self.notify(
            "turn/started",
            json!({"turn": {"id": self.turn, "status": "inProgress"}}),
        );
        reply(
            id,
            json!({"turn": {"id": self.turn, "status": "inProgress"}}),
        );
        match text(&input[0]["text"]) {
            "stall" | "steer stall" => {}
            "run hi" => {
                let mut tool = json!({
                    "type":"commandExecution", "id":run, "status":"inProgress",
                    "command":"echo hi", "cwd":self.cwd
                });
                self.notify("item/started", json!({"item": tool}));
                for delta in ["hi", "\nhi\n"] {
                    self.notify(
                        "item/commandExecution/outputDelta",
                        json!({"itemId": run, "delta": delta}),
                    );
                }
                tool["status"] = json!("completed");
                self.notify("item/completed", json!({"item": tool}));
                tool["aggregatedOutput"] = json!("hi\nhi\n");
                self.items.push(tool);
                self.end("completed", "ok");
            }
            "run long" => {
                let mut tool = json!({
                    "type":"commandExecution", "id":run, "status":"inProgress",
                    "command":"echo long", "cwd":self.cwd
                });
                self.notify("item/started", json!({"item": tool}));
                let chunks = [
                    format!("HEAD{}", "é".repeat(16 * 1024)),
                    "é".repeat(16 * 1024),
                    "TAIL!".into(),
                ];
                for delta in chunks {
                    self.notify(
                        "item/commandExecution/outputDelta",
                        json!({"itemId": run, "delta": delta}),
                    );
                }
                tool["status"] = json!("completed");
                self.notify("item/completed", json!({"item": tool}));
                self.items.push(tool);
                self.end("completed", "ok");
            }
            "run burst" => {
                let mut tool = json!({
                    "type":"commandExecution", "id":run, "status":"inProgress",
                    "command":"echo burst", "cwd":self.cwd
                });
                self.notify("item/started", json!({"item": tool}));
                for i in 0..40 {
                    self.notify(
                        "item/commandExecution/outputDelta",
                        json!({"itemId": run, "delta": format!("{i}\n")}),
                    );
                }
                tool["status"] = json!("completed");
                self.notify("item/completed", json!({"item": tool}));
                self.items.push(tool);
                self.end("completed", "ok");
            }
            "bad utf8" => {
                let mut out = io::stdout().lock();
                out.write_all(b"stray \xff\xfe bytes\n").unwrap();
                out.flush().unwrap();
                drop(out);
                self.end("completed", "survived");
            }
            #[cfg(unix)]
            "orphan" => {
                use std::os::unix::process::CommandExt;
                let mut child = Command::new("/bin/sleep")
                    .arg("60")
                    .process_group(0)
                    .spawn()
                    .unwrap();
                self.end(
                    "completed",
                    &format!("{} {}", std::process::id(), child.id()),
                );
                std::thread::spawn(move || child.wait());
            }
            "bg" | "task" => {
                self.clean();
                let child = Command::new(std::env::current_exe().unwrap())
                    .arg("--background")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .unwrap();
                let tool = json!({
                    "type":"commandExecution", "id":run, "status":"completed",
                    "command":"fake background command", "cwd":self.cwd,
                    "processId":child.id().to_string(), "aggregatedOutput":"running"
                });
                self.task = Some(child);
                self.notify("item/completed", json!({"item": tool}));
                self.items.push(tool);
                if input[0]["text"] == "task" {
                    self.end("completed", "background");
                }
            }
            "ask" => send(json!({
                "id":"permission", "method":"item/commandExecution/requestApproval",
                "params":{"threadId": self.id, "turnId":self.turn, "itemId":run, "command":"echo ask",
                          "cwd":self.cwd, "availableDecisions":["accept","decline","cancel"]}
            })),
            "resolve-ask" => {
                send(json!({
                    "id": "permission", "method": "item/commandExecution/requestApproval",
                    "params": {"threadId": self.id, "turnId": self.turn, "itemId": run,
                        "command": "echo resolve", "cwd": self.cwd,
                        "availableDecisions": ["accept", "decline", "cancel"]}
                }));
                let (home, thread, turn) = (self.home.clone(), self.id.clone(), self.turn.clone());
                std::thread::spawn(move || {
                    wait_lock(&home.join("resolve"));
                    send(json!({
                        "method": "serverRequest/resolved",
                        "params": {"threadId": thread, "requestId": "permission"}
                    }));
                    wait_lock(&home.join("done"));
                    let msg = json!({"type": "agentMessage", "id": "msg", "text": "resolved"});
                    send(json!({"method": "item/completed", "params": {"item": msg}}));
                    let done = json!({"id": turn, "status": "completed", "items": []});
                    send(json!({"method": "turn/completed", "params": {"turn": done}}));
                });
            }
            s if s.starts_with("run ") => send(json!({
                "id":"permission", "method":"item/commandExecution/requestApproval",
                "params":{"threadId": self.id, "turnId":self.turn, "itemId":run, "command":&s[4..],
                          "cwd":self.cwd, "availableDecisions":["accept","decline","cancel"]}
            })),
            "question" => send(json!({
                "id":"question", "method":"item/tool/requestUserInput",
                "params":{"threadId": self.id, "turnId":self.turn, "itemId":"ask",
                    "questions":[{"id":"color", "question":"What color?", "header":"Color",
                        "options":[{"label":"Blue", "description":"A color"}]}]}
            })),
            "model" | "You have new messages" => self.end(
                "completed",
                &format!("{} {} {}", self.model, self.effort, self.sandbox),
            ),
            "host" => {
                self.host(json!({"action":"done", "args":{"nothing_found":true}}));
                self.end("completed", "called host");
            }
            s if s.starts_with("act ") => {
                self.host(serde_json::from_str(&s[4..]).unwrap());
                self.end("completed", "called host");
            }
            #[cfg(unix)]
            "scratch environment" => {
                let out = Command::new("/bin/sh")
                    .args(["-c", r#"printf '%s\n' "$TMPDIR" "$TMP" "$TEMP" "$GRADLE_USER_HOME" "$ANDROID_HOME" "$JAVA_HOME""#])
                    .current_dir(&self.cwd)
                    .output().unwrap();
                assert!(out.status.success());
                self.end("completed", &String::from_utf8(out.stdout).unwrap());
            }
            #[cfg(unix)]
            "gradle store" | "gradle load" => {
                let script = if input[0]["text"] == "gradle store" {
                    r#"printf 'cached' > "$GRADLE_USER_HOME/download""#
                } else {
                    r#"cat "$GRADLE_USER_HOME/download""#
                };
                let out = Command::new("/bin/sh")
                    .args(["-c", script])
                    .current_dir(&self.cwd)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                self.end("completed", &String::from_utf8(out.stdout).unwrap());
            }
            s @ ("limit" | "overloaded") => {
                let (message, info) = match s {
                    "limit" => ("Limit reached.", "usageLimitExceeded"),
                    _ => ("Selected model is at capacity.", "serverOverloaded"),
                };
                let error = json!({"message": message, "codexErrorInfo": info});
                let turn =
                    json!({"id": self.turn, "status": "failed", "items": [], "error": error});
                self.turns.push(turn.clone());
                self.notify("turn/completed", json!({"turn": turn}));
            }
            "mid-turn limits" => {
                let used = 12 + self.turns.len() + 1;
                self.notify(
                    "account/rateLimits/updated",
                    json!({"rateLimits": {
                        "limitId": "codex",
                        "primary": {"usedPercent": used, "windowDurationMins": 300, "resetsAt": 1800000000}
                    }}),
                );
                self.end("completed", "updated");
            }
            "crash" => {
                self.clean();
                eprintln!("died in its turn");
                std::process::exit(9);
            }
            s => self.end("completed", s.strip_prefix("say ").unwrap_or(s)),
        }
    }

    fn steer(&mut self, id: &Value, p: &Value) {
        assert_eq!(p["threadId"], self.id);
        if self.items.is_empty() || p["expectedTurnId"] != self.turn {
            return error(id, "no matching active turn");
        }
        let text = text(&p["input"][0]["text"]);
        if text == "refuse steer" {
            return error(id, "steering refused");
        }
        if text == "finish then reject steer" {
            self.steer_reply = Some((id.clone(), false));
            self.end("completed", "first turn finished");
            return;
        }
        let item = json!({
            "type": "userMessage",
            "id": format!("steer-{}", self.items.len()),
            "content": p["input"]
        });
        self.items.push(item.clone());
        self.notify("item/started", json!({"item": item}));
        self.notify("item/completed", json!({"item": item}));
        if text == "disconnect steer" {
            std::process::exit(9);
        }
        if text == "finish with steer" {
            self.steer_reply = Some((id.clone(), true));
            self.end("completed", text);
            return;
        }
        reply(id, json!({"turnId": self.turn}));
    }

    fn end(&mut self, status: &str, text: &str) {
        if !text.is_empty() {
            let item = json!({"type": "agentMessage", "id": "message", "text": text});
            let at = text.char_indices().nth(2).map_or(text.len(), |(i, _)| i);
            for delta in [&text[..at], &text[at..]] {
                self.notify(
                    "item/agentMessage/delta",
                    json!({"itemId": "message", "delta": delta}),
                );
            }
            self.notify("item/completed", json!({"item": item}));
            self.items.push(item);
        }
        let turn =
            json!({"id": self.turn, "status":status, "items":std::mem::take(&mut self.items)});
        self.turns.push(turn.clone());
        self.record();
        self.tokens += 1;
        self.notify(
            "thread/tokenUsage/updated",
            json!({"tokenUsage":{
                "last":{"totalTokens": 16, "inputTokens": 12, "outputTokens": 4},
                "total":{"inputTokens":self.tokens * 12,"outputTokens":self.tokens * 4},
                "modelContextWindow":200
            }}),
        );
        self.notify("turn/completed", json!({"turn": turn}));
    }

    fn notify(&self, method: &str, mut params: Value) {
        params["threadId"] = json!(self.id);
        params["turnId"] = json!(self.turn);
        send(json!({"method": method, "params": params}));
    }

    fn clean(&mut self) {
        if let Some(mut child) = self.task.take() {
            let _ = child.kill();
            child.wait().unwrap();
        }
    }

    fn record(&self) {
        if self.ephemeral {
            return;
        }
        let dir = self.home.join("sessions");
        fs::create_dir_all(&dir).unwrap();
        let mut file = fs::File::create(dir.join(rollout(&self.id))).unwrap();
        let meta = json!({"type":"session_meta", "payload":{"id":self.id, "cwd":self.cwd}});
        writeln!(file, "{meta}").unwrap();
        for turn in &self.turns {
            for item in turn["items"].as_array().unwrap() {
                let event = match item["type"].as_str() {
                    Some("userMessage") => json!({"type":"event_msg", "payload":{
                        "type":"user_message", "message":item["content"][0]["text"]
                    }}),
                    Some("agentMessage") => json!({"type":"response_item", "payload":{
                        "type":"message", "role":"assistant", "content":[{"text":item["text"]}]
                    }}),
                    _ => continue,
                };
                writeln!(file, "{event}").unwrap();
            }
        }
        let turns = serde_json::to_vec(&self.turns).unwrap();
        fs::write(self.home.join(format!("{}.json", self.id)), turns).unwrap();
    }

    fn host(&self, arguments: Value) {
        let url = self.server.as_ref().expect("host tools configured");
        let secret = url.rsplit('/').next().unwrap();
        assert!(!self.args.iter().any(|a| a.contains(secret)));
        let (session, _) = post(
            url,
            None,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        );
        let session = session.expect("Mcp-Session-Id header");
        let (_, reply) = post(
            url,
            Some(&session),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"detached_act","arguments":arguments}}),
        );
        let body: Value = serde_json::from_str(&reply).unwrap();
        assert_ne!(body["result"]["isError"], true);
    }
}

fn wait_lock(path: &Path) {
    if let Ok(gate) = OpenOptions::new().read(true).write(true).open(path) {
        let _ = gate.lock();
    }
}

fn post(url: &str, session: Option<&str>, body: &Value) -> (Option<String>, String) {
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut s = TcpStream::connect(host).unwrap();
    let body = body.to_string();
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(id) = session {
        head.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    write!(s, "{head}\r\n{body}").unwrap();
    s.shutdown(Shutdown::Write).unwrap();
    let mut reply = String::new();
    s.read_to_string(&mut reply).unwrap();
    let (head, body) = reply.split_once("\r\n\r\n").unwrap_or((&reply, ""));
    let status = head.lines().next().unwrap_or_default();
    assert!(
        status.starts_with("HTTP/1.1 2"),
        "unexpected status: {status}"
    );
    let session = head.lines().find_map(|l| {
        let (k, v) = l.split_once(": ")?;
        k.eq_ignore_ascii_case("mcp-session-id")
            .then(|| v.to_string())
    });
    (session, body.to_string())
}

fn new_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let hi = (nanos as u64) ^ (u64::from(std::process::id()) << 32);
    let lo = NEXT.fetch_add(1, Ordering::Relaxed);
    let id = format!("{hi:016x}{lo:016x}");
    format!(
        "{}-{}-{}-{}-{}",
        &id[..8],
        &id[8..12],
        &id[12..16],
        &id[16..20],
        &id[20..32]
    )
}

fn rollout(id: &str) -> String {
    format!("rollout-2026-11-27T00-00-00-{id}.jsonl")
}

fn model(id: &str, label: &str, default: bool, efforts: &[&str]) -> Value {
    let efforts: Vec<_> = efforts
        .iter()
        .map(|e| json!({"reasoningEffort": e}))
        .collect();
    json!({
        "id":id, "model":id, "displayName":label, "isDefault":default,
        "supportedReasoningEfforts":efforts, "defaultReasoningEffort":"low",
        "inputModalities":["text","image"]
    })
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

fn reply(id: &Value, result: Value) {
    send(json!({"id":id, "result":result}));
}

fn error(id: &Value, message: &str) {
    send(json!({"id":id, "error":{"code":-32602, "message":message}}));
}

fn send(value: Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}
