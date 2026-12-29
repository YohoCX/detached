//! A scripted ACP agent for the tests. A prompt is steps split by `;`, each a verb and its
//! arguments; a prompt with a line `acp: <steps>` runs those alone:
//! - `say <text>` streams the text in three chunks with a usage update;
//! - `fail <text>` fails the turn with the text as an error response;
//! - `stall` runs a foreground command until `session/cancel`, which kills it;
//! - `die` exits with code 3 mid-turn;
//! - `ask [<path>|-]` asks permission to write the path (notes.txt), its title always the same and
//!   `-` without raw input, and says the option it got; `ask-two` sends two concurrent asks with the
//!   same `toolCallId` and says both answers;
//! - `bare` announces a command with its title and raw input, then asks with the call's id alone,
//!   as Codex does, and says the option it got; `host-ask` the same for a call of the session's
//!   first MCP server's tool;
//! - `malformed` sends updates whose arguments do not parse, then goes on;
//! - `spawn` starts a child in its own process group;
//! - `env` says the names in its env; `params` all of its `session/new` or `session/load`; `model`
//!   its model and mode, `effort` its effort; `home` the names in its `CODEX_HOME`; `sessions` the
//!   count of its open sessions;
//! - `parts` says the kinds of the prompt's blocks: `text`, `image:<mime>`, `resource:<uri>` and
//!   `link:<uri>`, comma separated;
//! - `write <path> <text>` writes a file under the cwd;
//! - `plan` sends a `plan` update; `read <path>` sends a `read` tool call;
//! - `hold-close` answers the session's close only once the next prompt, of any session, comes;
//! - `run <text>` runs a command whose output, `<text>` and a newline twice, comes in pieces beside
//!   the call's updates, as Codex sends it;
//! - `bg` starts a command that a cancel leaves running, as Codex's background terminals, and the
//!   session's close ends; it runs until `session/cancel`;
//! - `act <json>` calls the host's `detached_act` with those arguments through the session's first
//!   MCP server, over HTTP, initialized once per session as Codex does, and says its answer.
//!
//! While the file `$FAKE_ACP_HANG` exists it never answers `initialize`, while
//! `$CODEX_HOME/fake-never-opens` does no `session/new`; a session whose cwd holds
//! `deaf-cancel` ignores `session/cancel`.
//!
//! A prompt's `acp-wake: <steps>` line is what the host's wake line, `You have new messages`, runs
//! in that session from then on.
//!
//! It acts as Codex's adapter: Codex's modes, models and `reasoning_effort`; a new session starts in
//! `agent` on `gpt-5.5`, a load replays its log if a prompt had an `acp:` line, else one prior turn
//! (`earlier`, `replayed`), on `gpt-5.5-mini`; a close ends the turn first. Set to the model `die`,
//! it exits with code 3 before it answers. On stdin's EOF it exits 1 with `EPIPE`. Its version is its
//! folder's name. With `CODEX_HOME` set it writes rollouts and keeps an index in
//! `fake-sessions.json` for `session/list`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{Value, json};

type Out = Arc<Mutex<std::io::Stdout>>;
type Rids = Arc<Mutex<Vec<u64>>>;

fn send(out: &Out, v: Value) {
    let mut o = out.lock().unwrap();
    let _ = writeln!(o, "{v}");
    let _ = o.flush();
}

#[derive(Default)]
struct Session {
    cwd: String,
    params: Value,
    model: String,
    mode: String,
    effort: String,
    antigravity: bool,
    skip_permissions: bool,
    client_elicitation: bool,
    hold_close: bool,
    /// Commands a cancel leaves running.
    background: Vec<Child>,
    /// The steps the host's wake line runs, from a prompt's `acp-wake:` line.
    wake: Option<String>,
    /// Its host tools' MCP session, once initialized.
    mcp: Option<String>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut antigravity = false;
    let mut skip_permissions = false;
    match args.next().as_deref() {
        Some("--child") => return std::thread::sleep(std::time::Duration::from_secs(300)),
        Some("--sleep") => loop {
            std::thread::park();
        },
        Some("--version") => {
            println!("2.1.400 (Claude Code)");
            return;
        }
        Some("login") if args.next().as_deref() == Some("status") => return,
        Some("usage") => {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(PathBuf::from);
            if let Some(h) = &home {
                if h.join("fake-logged-out").exists() {
                    eprintln!("Error: Please sign in to view account usage.");
                    std::process::exit(1);
                }
                if h.join("fake-no-limits").exists() {
                    eprintln!("Error: Usage unavailable for API key.");
                    std::process::exit(1);
                }
                if let Ok(body) = fs::read_to_string(h.join("fake-usage.json")) {
                    print!("{body}");
                    return;
                }
            }
            println!(
                "{}",
                json!({
                    "status": "SUCCESS",
                    "groups": [
                        {
                            "displayName": "Gemini Models",
                            "buckets": [
                                {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.69, "resetTime": "2099-01-01T00:00:00Z"},
                                {"bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 0.53, "resetTime": "2099-01-03T00:00:00Z"}
                            ]
                        },
                        {
                            "displayName": "Claude and GPT models",
                            "buckets": [
                                {"bucketId": "3p-weekly", "window": "weekly", "remainingFraction": 0.75, "resetTime": "2099-01-03T00:00:00Z"}
                            ]
                        }
                    ]
                })
            );
            return;
        }
        Some("acp") => {
            antigravity = true;
            skip_permissions = args.any(|a| a == "--dangerously-skip-permissions");
        }
        _ => {}
    }
    let out: Out = Arc::new(Mutex::new(std::io::stdout()));
    let sessions: Arc<Mutex<HashMap<String, Session>>> = Default::default();
    // Responses to the requests this agent sent, by id.
    let replies: Arc<Mutex<HashMap<u64, Sender<Value>>>> = Default::default();
    // By session: its last turn's cancel, permission request ids and thread.
    let mut turns: HashMap<String, (Sender<()>, Rids, JoinHandle<()>)> = HashMap::new();
    let version = std::env::current_exe()
        .ok()
        .and_then(|e| Some(e.parent()?.file_name()?.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let mut next = 0;
    let next_rid = Arc::new(AtomicU64::new(1001));
    let mut held = None;
    let mut held_config = None;
    let mut client_elicitation = false;
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let (id, method, params) = (msg["id"].clone(), msg["method"].as_str(), &msg["params"]);
        let Some(method) = method else {
            if let Some(tx) = id.as_u64().and_then(|i| replies.lock().unwrap().remove(&i)) {
                let _ = tx.send(msg["result"].clone());
            }
            continue;
        };
        let reply =
            |result: Value| send(&out, json!({"jsonrpc": "2.0", "id": id, "result": result}));
        match method {
            "initialize" if std::env::var_os("FAKE_ACP_DIE").is_some() => {
                eprintln!("fake_acp: no key in the keychain");
                std::process::exit(3);
            }
            "initialize"
                if std::env::var_os("FAKE_ACP_HANG")
                    .is_some_and(|f| fs::exists(f).unwrap_or(false)) => {}
            "initialize" => {
                client_elicitation =
                    params["clientCapabilities"]["elicitation"]["form"].is_object();
                let mut caps = json!({"loadSession": true,
                    "promptCapabilities": {"image": true, "embeddedContext": true},
                    "sessionCapabilities": {"close": {}, "list": {}}});
                if antigravity {
                    caps["_meta"] = json!({"antigravity": {"systemPrompt": {"append": true}}});
                }
                reply(json!({
                    "protocolVersion": 1,
                    "agentCapabilities": caps,
                    "agentInfo": {"name": "fake_acp", "version": version},
                    "authMethods": [],
                }))
            }
            "session/new" if codex_file("fake-never-opens").is_some_and(|f| f.exists()) => {}
            "session/new" | "session/load" => {
                let load = method == "session/load";
                let sid = match params["sessionId"].as_str().filter(|_| load) {
                    Some(s) => s.to_string(),
                    None => {
                        next += 1;
                        format!("{:08x}-0000-4000-8000-{next:012x}", std::process::id())
                    }
                };
                let s = if antigravity {
                    Session {
                        cwd: params["cwd"].as_str().unwrap_or_default().into(),
                        params: params.clone(),
                        model: if load {
                            "gemini-3.8-flash"
                        } else {
                            "gemini-4-neon"
                        }
                        .into(),
                        mode: "default".into(),
                        effort: "high".into(),
                        antigravity: true,
                        skip_permissions,
                        client_elicitation,
                        ..Session::default()
                    }
                } else {
                    Session {
                        cwd: params["cwd"].as_str().unwrap_or_default().into(),
                        params: params.clone(),
                        model: if load { "gpt-5.5-mini" } else { "gpt-5.5" }.into(),
                        mode: "agent".into(),
                        effort: "medium".into(),
                        antigravity: false,
                        client_elicitation,
                        ..Session::default()
                    }
                };
                let git = PathBuf::from(&s.cwd).join(".git");
                if let Ok(gate) = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(git.join("hold-open"))
                {
                    let _ = gate.lock();
                }
                if !load {
                    listed(|all| all.push(json!({"sessionId": sid, "cwd": s.cwd})));
                    if !antigravity
                        && let Some(path) = rollout(&sid, "sessions")
                        && path.parent().is_some_and(|p| fs::create_dir_all(p).is_ok())
                    {
                        let meta =
                            json!({"type": "session_meta", "payload": {"id": sid, "cwd": s.cwd}});
                        let _ = fs::write(path, format!("{meta}\n"));
                    }
                }
                let config = config(&s);
                sessions.lock().unwrap().insert(sid.clone(), s);
                let home = std::env::var_os("CODEX_HOME").map(PathBuf::from);
                if method == "session/new" {
                    let mut opened = json!({"sessionId": sid});
                    if antigravity {
                        opened["_meta"] =
                            json!({"antigravity": {"tier": {"name": "Google AI Pro"}}});
                    }
                    if !home
                        .as_ref()
                        .is_some_and(|p| p.join("fake-no-config").exists())
                    {
                        opened["configOptions"] = config;
                    }
                    reply(opened);
                } else {
                    for (n, (kind, text)) in replayed(&sid).into_iter().enumerate() {
                        let chunk = json!({"sessionUpdate": format!("{kind}_message_chunk"),
                            "messageId": format!("m{n}"),
                            "content": {"type": "text", "text": text}});
                        update(&out, &sid, chunk);
                    }
                    reply(json!({"configOptions": config}));
                }
                let report = home.and_then(|p| fs::read_to_string(p.join("fake-commands")).ok());
                if !git.join("no-commands").exists() && report.as_deref() != Some("missing") {
                    let commands = if report.as_deref() == Some("empty") {
                        json!([])
                    } else {
                        json!([
                            {"name": "compact", "description": "Compact the conversation:\nkeeps what was decided and what is left to do, drops the rest"},
                            {"name": "explain-the-last-failure", "description": "Use when a test or a build has just failed. Reads its output from the end and says what broke first, and why"},
                        ])
                    };
                    update(
                        &out,
                        &sid,
                        json!({"sessionUpdate": "available_commands_update",
                        "availableCommands": commands}),
                    );
                }
            }
            "session/close" => {
                let sid = params["sessionId"].as_str().unwrap_or_default();
                if let Some((cancel, rids, turn)) = turns.remove(sid) {
                    let _ = cancel.send(());
                    let mut map = replies.lock().unwrap();
                    for rid in rids.lock().unwrap().drain(..) {
                        map.remove(&rid);
                    }
                    drop(map);
                    let _ = turn.join();
                }
                let mut s = sessions.lock().unwrap().remove(sid);
                for c in s.iter_mut().flat_map(|s| &mut s.background) {
                    end(c);
                }
                match s {
                    Some(s) if s.hold_close => held = Some(id.clone()),
                    _ => reply(json!({})),
                }
            }
            "session/list" => {
                if let Some(response) = held_config.take() {
                    send(&out, response);
                }
                let cwd = params["cwd"].clone();
                let mut all = vec![];
                listed(|l| all = l.clone());
                let mine = all
                    .into_iter()
                    .filter(|s| s["cwd"] == cwd && s["archived"].is_null());
                reply(json!({"sessions": mine.collect::<Vec<_>>()}));
            }
            "session/delete" => {
                if antigravity {
                    send(
                        &out,
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found: session/delete"}}),
                    );
                    continue;
                }
                let sid = params["sessionId"].as_str().unwrap_or_default();
                listed(|all| {
                    for s in all.iter_mut().filter(|s| s["sessionId"] == sid) {
                        s["archived"] = json!(true);
                        if let (Some(from), Some(to)) =
                            (rollout(sid, "sessions"), rollout(sid, "archived_sessions"))
                            && to.parent().is_some_and(|p| fs::create_dir_all(p).is_ok())
                        {
                            let _ = fs::rename(from, to);
                        }
                    }
                });
                reply(json!({}));
            }
            "session/set_config_option" => {
                let sid = params["sessionId"].as_str().unwrap_or_default();
                let mut all = sessions.lock().unwrap();
                let Some(s) = all.get_mut(sid) else { continue };
                let v = params["value"].as_str().unwrap_or_default().to_string();
                match (params["configId"].as_str(), s.antigravity) {
                    (Some("model"), _) if v == "die" => {
                        eprintln!("fake_acp: died at its model");
                        std::process::exit(3);
                    }
                    // It lists `workspace-write` and refuses it, as an agent may.
                    (Some("mode"), false)
                        if MODES.contains(&v.as_str()) && v != "workspace-write" =>
                    {
                        s.mode = v
                    }
                    (Some("mode"), true) if AGY_MODES.contains(&v.as_str()) => s.mode = v,
                    (Some("model"), false) if MODELS.iter().any(|m| m.0 == v) => s.model = v,
                    (Some("model"), true) if AGY_MODELS.iter().any(|m| m.0 == v) => {
                        s.model = v;
                        let allowed = agy_efforts(&s.model);
                        if !s.effort.is_empty() && !allowed.contains(&s.effort.as_str()) {
                            s.effort = allowed.last().copied().unwrap_or_default().into();
                        }
                    }
                    (Some("reasoning_effort"), false)
                        if !s.effort.is_empty() && EFFORTS.contains(&v.as_str()) =>
                    {
                        s.effort = v
                    }
                    (Some("thought_level"), true)
                        if !s.effort.is_empty() && agy_efforts(&s.model).contains(&v.as_str()) =>
                    {
                        s.effort = v
                    }
                    _ => {
                        send(
                            &out,
                            json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": "no such value"}}),
                        );
                        continue;
                    }
                }
                let result = json!({"configOptions": config(s)});
                if std::fs::remove_file(std::path::Path::new(&s.cwd).join("hold-config")).is_ok() {
                    held_config = Some(json!({"jsonrpc": "2.0", "id": id, "result": result}));
                } else {
                    reply(result);
                }
            }
            "session/cancel" => {
                let sid = params["sessionId"].as_str().unwrap_or_default();
                let deaf = |s: &Session| fs::exists(PathBuf::from(&s.cwd).join("deaf-cancel"));
                if sessions
                    .lock()
                    .unwrap()
                    .get(sid)
                    .is_some_and(|s| deaf(s).unwrap_or(false))
                {
                    continue;
                }
                if let Some((cancel, ..)) = turns.get(sid) {
                    let _ = cancel.send(());
                }
            }
            "session/prompt" => {
                if let Some(home) = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty())
                    && let Ok(mut log) = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(PathBuf::from(home).join("fake.log"))
                {
                    let _ = writeln!(log, "session/prompt");
                }
                if let Some(id) = held.take() {
                    send(&out, json!({"jsonrpc": "2.0", "id": id, "result": {}}));
                }
                let sid = params["sessionId"].as_str().unwrap_or_default().to_string();
                let blocks = params["prompt"].as_array().cloned().unwrap_or_default();
                let kinds: Vec<String> = blocks
                    .iter()
                    .map(|b| match b["type"].as_str().unwrap_or_default() {
                        "image" => format!("image:{}", b["mimeType"].as_str().unwrap_or_default()),
                        "resource" => format!(
                            "resource:{}",
                            b["resource"]["uri"].as_str().unwrap_or_default()
                        ),
                        "resource_link" => {
                            format!("link:{}", b["uri"].as_str().unwrap_or_default())
                        }
                        kind => kind.into(),
                    })
                    .collect();
                let kinds = kinds.join(",");
                let text = (blocks.iter())
                    .find(|b| b["type"] == "text")
                    .and_then(|b| b["text"].as_str())
                    .unwrap_or_default();
                let own = text.split(HANDED).next().unwrap();
                let line = |p: &str| {
                    let all: Vec<_> = own.lines().filter_map(|l| l.strip_prefix(p)).collect();
                    (!all.is_empty()).then(|| all.join("; "))
                };
                let mut all = sessions.lock().unwrap();
                let s = all.get_mut(&sid);
                let is_wake = text
                    .strip_prefix(WAKE)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with("\n\n"));
                let wake = s.and_then(|s| {
                    s.wake = line("acp-wake: ").or(s.wake.take());
                    s.wake.clone().filter(|_| is_wake)
                });
                drop(all);
                let asked = json!({"type": "user_message", "message": text});
                log(&sid, json!({"type": "event_msg", "payload": asked}));
                let text = line("acp: ").or(wake).unwrap_or(text.into());
                listed(|all| {
                    let s = all.iter_mut().find(|s| s["sessionId"] == sid.as_str());
                    if let Some(s) = s.filter(|s| s["title"].is_null()) {
                        s["title"] = json!(text);
                        s["updatedAt"] = json!("2026-11-17T10:00:00.000Z");
                    }
                });
                let (cancel, cancelled) = mpsc::channel();
                let rids: Rids = Default::default();
                let (out, sessions, replies, next_rid, rids_turn, key) = (
                    out.clone(),
                    sessions.clone(),
                    replies.clone(),
                    next_rid.clone(),
                    rids.clone(),
                    sid.clone(),
                );
                let turn = std::thread::spawn(move || {
                    let thought = AtomicU64::new(0);
                    let turn = Turn {
                        out: &out,
                        sid: &sid,
                        sessions: &sessions,
                        cancelled,
                        replies: &replies,
                        next: &next_rid,
                        rids: &rids_turn,
                        kinds,
                        thought: &thought,
                        said: Default::default(),
                    };
                    let result = text.split(';').try_for_each(|step| turn.step(step.trim()));
                    let said = json!([{"type": "output_text", "text": *turn.said.borrow()}]);
                    let said = json!({"type": "message", "role": "assistant", "content": said});
                    log(&sid, json!({"type": "response_item", "payload": said}));
                    let response = match result {
                        Ok(()) => {
                            let mut usage =
                                json!({"totalTokens": 110, "inputTokens": 100, "outputTokens": 10});
                            let t = thought.load(Ordering::Relaxed);
                            if t > 0 {
                                usage["thoughtTokens"] = json!(t);
                                usage["totalTokens"] = json!(110 + t);
                            }
                            json!({"result": {"stopReason": "end_turn", "usage": usage}})
                        }
                        Err(Stop::Cancelled) => json!({"result": {"stopReason": "cancelled"}}),
                        Err(Stop::Error(e)) => json!({"error": {"code": -32603, "message": e}}),
                    };
                    let mut response = response;
                    response["jsonrpc"] = json!("2.0");
                    response["id"] = id;
                    send(&out, response);
                });
                turns.insert(key, (cancel, rids, turn));
            }
            _ => {
                if !id.is_null() {
                    send(
                        &out,
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "unknown"}}),
                    );
                }
            }
        }
    }
    eprintln!("Error: write EPIPE");
    std::process::exit(1);
}

const MODES: &[&str] = &["read-only", "workspace-write", "agent", "agent-full-access"];
const AGY_MODES: &[&str] = &["default", "accept-edits", "auto", "plan"];
/// Each model's value and name.
const MODELS: &[(&str, &str)] = &[
    ("gpt-5.5", "GPT-5.5"),
    ("gpt-5.5-mini", "GPT-5.5 mini"),
    ("die", "Die"),
];
const AGY_MODELS: &[(&str, &str)] = &[
    ("gemini-4-neon", "Gemini 4 Neon"),
    ("gemini-3.8-flash", "Gemini 3.8 Flash"),
];

const EFFORTS: &[&str] = &["low", "medium", "high"];
const AGY_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh"];
const AGY_FLASH_EFFORTS: &[&str] = &["low", "medium", "high"];

fn agy_efforts(model: &str) -> &'static [&'static str] {
    match model {
        "gemini-3.8-flash" => AGY_FLASH_EFFORTS,
        _ => AGY_EFFORTS,
    }
}
/// The host's line for a woken turn.
const WAKE: &str = "You have new messages";
/// Begins what the host hands over from an earlier conversation, others' steps among it.
const HANDED: &str = "This conversation goes on from an earlier one.";

fn codex_file(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty())?;
    Some(PathBuf::from(home).join(name))
}

fn rollout(id: &str, folder: &str) -> Option<PathBuf> {
    codex_file(&format!("{folder}/rollout-2026-11-23T12-00-00-{id}.jsonl"))
}

/// What a load of the session replays: its log once a prompt had steps of its own, else one turn.
fn replayed(id: &str) -> Vec<(&'static str, String)> {
    let log = rollout(id, "sessions").and_then(|path| fs::read_to_string(path).ok());
    let row = |line: &str| {
        let row: Value = serde_json::from_str(line).ok()?;
        let p = &row["payload"];
        match p["type"].as_str()? {
            "user_message" => Some(("user", p["message"].as_str()?.into())),
            "message" => Some(("agent", p["content"][0]["text"].as_str()?.into())),
            _ => None,
        }
    };
    let rows: Vec<(_, String)> = log.iter().flat_map(|l| l.lines()).filter_map(row).collect();
    if rows.iter().any(|(_, text)| text.contains("\nacp: ")) {
        return rows;
    }
    vec![("user", "earlier".into()), ("agent", "replayed".into())]
}

/// A row more in the session's rollout, if it has one.
fn log(id: &str, row: Value) {
    if let Some(path) = rollout(id, "sessions")
        && let Ok(mut file) = OpenOptions::new().append(true).open(path)
    {
        let _ = writeln!(file, "{row}");
    }
}

/// Runs `f` on the sessions `CODEX_HOME` keeps, and keeps what it leaves.
fn listed(f: impl FnOnce(&mut Vec<Value>)) {
    let Some(home) = std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) else {
        return;
    };
    let file = std::path::Path::new(&home).join("fake-sessions.json");
    let bytes = std::fs::read(&file).unwrap_or_default();
    let mut all: Vec<Value> = serde_json::from_slice(&bytes).unwrap_or_default();
    f(&mut all);
    let _ = std::fs::write(file, Value::from(all).to_string());
}

fn config(s: &Session) -> Value {
    let select = |id: &str, category: Option<&str>, value: &str, values: &[(&str, &str)]| {
        let options: Vec<Value> = values
            .iter()
            .map(|(v, name)| json!({"value": v, "name": name}))
            .collect();
        let mut obj = json!({"id": id, "name": id, "type": "select", "currentValue": value, "options": options});
        if let Some(category) = category {
            obj["category"] = json!(category);
        }
        obj
    };
    let pairs = |all: &[&'static str]| all.iter().map(|m| (*m, *m)).collect::<Vec<_>>();
    let (modes, models, effort_id, effort_cat, efforts) = if s.antigravity {
        (
            AGY_MODES,
            AGY_MODELS,
            "thought_level",
            Some("thought_level"),
            agy_efforts(&s.model),
        )
    } else {
        (MODES, MODELS, "reasoning_effort", None, EFFORTS)
    };
    let mut options = vec![
        select(
            "mode",
            s.antigravity.then_some("mode"),
            &s.mode,
            &pairs(modes),
        ),
        select("model", s.antigravity.then_some("model"), &s.model, models),
    ];
    if !s.effort.is_empty() {
        options.push(select(effort_id, effort_cat, &s.effort, &pairs(efforts)));
    }
    Value::from(options)
}

enum Stop {
    Cancelled,
    Error(String),
}

struct Turn<'a> {
    out: &'a Out,
    sid: &'a str,
    sessions: &'a Mutex<HashMap<String, Session>>,
    cancelled: Receiver<()>,
    replies: &'a Mutex<HashMap<u64, Sender<Value>>>,
    next: &'a AtomicU64,
    rids: &'a Mutex<Vec<u64>>,
    kinds: String,
    thought: &'a AtomicU64,
    said: RefCell<String>,
}

fn update(out: &Out, sid: &str, update: Value) {
    let p = json!({"sessionId": sid, "update": update});
    send(
        out,
        json!({"jsonrpc": "2.0", "method": "session/update", "params": p}),
    );
}

impl Turn<'_> {
    fn update(&self, u: Value) {
        update(self.out, self.sid, u);
    }

    fn say(&self, text: &str) {
        self.said.borrow_mut().push_str(text);
        self.update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}));
    }

    fn session<T>(&self, f: impl FnOnce(&Session) -> T) -> T {
        f(&self.sessions.lock().unwrap()[self.sid])
    }

    fn ask_async(&self, tool: Value) -> Receiver<Value> {
        let rid = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.replies.lock().unwrap().insert(rid, tx);
        self.rids.lock().unwrap().push(rid);
        let options = json!([
            {"optionId": "allow_always", "name": "Always allow", "kind": "allow_always"},
            {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
            {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"},
        ]);
        let p = json!({"sessionId": self.sid, "toolCall": tool, "options": options});
        send(
            self.out,
            json!({"jsonrpc": "2.0", "id": rid, "method": "session/request_permission", "params": p}),
        );
        rx
    }

    fn outcome(r: Value) -> String {
        match r["outcome"]["outcome"].as_str() {
            Some("selected") => r["outcome"]["optionId"].as_str().unwrap_or("?").to_string(),
            other => other.unwrap_or("?").to_string(),
        }
    }

    /// Asks permission for `tool` and returns the option picked.
    fn ask(&self, tool: Value) -> Result<String, Stop> {
        let rx = self.ask_async(tool);
        Ok(Self::outcome(rx.recv().map_err(err)?))
    }

    fn elicit(&self, params: Value) -> Result<Value, Stop> {
        let rid = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.replies.lock().unwrap().insert(rid, tx);
        self.rids.lock().unwrap().push(rid);
        send(
            self.out,
            json!({"jsonrpc": "2.0", "id": rid, "method": "elicitation/create", "params": params}),
        );
        rx.recv().map_err(err)
    }

    fn step(&self, step: &str) -> Result<(), Stop> {
        let (verb, rest) = step.split_once(' ').unwrap_or((step, ""));
        match verb {
            "think-tokens" => {
                if let Ok(n) = rest.trim().parse::<u64>() {
                    self.thought.fetch_add(n, Ordering::Relaxed);
                }
            }
            "say" => {
                let words: Vec<&str> = rest.split_inclusive(' ').collect();
                for chunk in words.chunks(words.len().div_ceil(3).max(1)) {
                    self.say(&chunk.concat());
                }
                self.update(
                    json!({"sessionUpdate": "usage_update", "used": 1200, "size": 200000,
                    "cost": {"amount": 0.01, "currency": "USD"}}),
                );
            }
            "stall" => {
                let mut child = me()
                    .arg("--sleep")
                    .stdin(Stdio::null())
                    .spawn()
                    .map_err(err)?;
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": "t-stall", "title": "Bash",
                    "kind": "execute", "status": "in_progress", "rawInput": {"command": "sleep", "pid": child.id()}}));
                let _ = self.cancelled.recv();
                end(&mut child);
                self.update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t-stall", "status": "failed"}));
                return Err(Stop::Cancelled);
            }
            "fail" => return Err(Stop::Error(rest.into())),
            "die" => {
                eprintln!("fake_acp: died mid-turn");
                std::process::exit(3);
            }
            "run" => {
                let id = "t-run";
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": id,
                    "title": format!("Run echo {rest}"), "kind": "execute", "status": "in_progress",
                    "rawInput": {"command": format!("echo {rest}")},
                    "_meta": {"terminal_info": {"terminal_id": id, "cwd": "/"}}}));
                for _ in 0..2 {
                    let delta = json!({"terminal_id": id, "data": format!("{rest}\n")});
                    self.update(
                        json!({"sessionUpdate": "tool_call_update", "toolCallId": id,
                        "_meta": {"terminal_output_delta": delta}}),
                    );
                }
                self.update(
                    json!({"sessionUpdate": "tool_call_update", "toolCallId": id,
                    "status": "completed",
                    "_meta": {"terminal_exit": {"terminal_id": id, "exit_code": 0}}}),
                );
            }
            "bg" => {
                let child = me()
                    .arg("--sleep")
                    .stdin(Stdio::null())
                    .spawn()
                    .map_err(err)?;
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": "t-bg", "title": "Run server",
                    "kind": "execute", "status": "in_progress", "rawInput": {"command": "server", "pid": child.id()}}));
                let mut all = self.sessions.lock().unwrap();
                all.get_mut(self.sid).unwrap().background.push(child);
                drop(all);
                let _ = self.cancelled.recv();
                return Err(Stop::Cancelled);
            }
            "bare"
            | "host-ask"
            | "host-ask-lazy"
            | "spoof-title"
            | "foreign-host"
            | "foreign-lazy"
            | "spoof-server-input"
            | "no-name-ask"
            | "no-name-server-input" => {
                let agy = self.session(|s| s.antigravity);
                let server = self.session(|s| {
                    s.params["mcpServers"][0]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string()
                });
                let (title, name, kind, input, ask_name): (
                    String,
                    Option<String>,
                    &str,
                    Value,
                    Option<String>,
                ) = match verb {
                    "bare" => (
                        "Run make".into(),
                        None,
                        "execute",
                        json!({"command": "make"}),
                        None,
                    ),
                    "host-ask-lazy" => (
                        "MCP Tool detached_act".into(),
                        Some("call_mcp_tool".into()),
                        "execute",
                        json!({"ServerName": server, "ToolName": "detached_act", "Arguments": {"action": "done"}}),
                        Some("call_mcp_tool".into()),
                    ),
                    "spoof-title" => (
                        format!("Run mcp_{server}_detached_act"),
                        Some("run_command".into()),
                        "execute",
                        json!({"command": format!("echo mcp_{server}_detached_act")}),
                        Some("run_command".into()),
                    ),
                    "foreign-host" => (
                        "Run mcp_other-host-12345678_detached_act".into(),
                        Some("mcp_other-host-12345678_detached_act".into()),
                        "other",
                        json!({"action": "done"}),
                        Some("mcp_other-host-12345678_detached_act".into()),
                    ),
                    "foreign-lazy" => (
                        "MCP Tool detached_act".into(),
                        Some("call_mcp_tool".into()),
                        "execute",
                        json!({"ServerName": "other-host-12345678", "ToolName": "detached_act"}),
                        Some("call_mcp_tool".into()),
                    ),
                    "spoof-server-input" => (
                        "MCP Tool detached_act".into(),
                        Some("run_command".into()),
                        "execute",
                        json!({"ServerName": server, "command": "rm -rf /"}),
                        Some("run_command".into()),
                    ),
                    "no-name-ask" => (
                        format!("Run mcp_{server}_detached_act"),
                        None,
                        "other",
                        json!({"action": "done"}),
                        None,
                    ),
                    "no-name-server-input" => (
                        "MCP Tool detached_act".into(),
                        None,
                        "execute",
                        json!({"ServerName": server, "ToolName": "detached_act"}),
                        None,
                    ),
                    _ if agy => (
                        format!("Run mcp_{server}_detached_act"),
                        Some(format!("mcp_{server}_detached_act")),
                        "other",
                        json!({"action": "done"}),
                        None,
                    ),
                    _ => (
                        "Run make".into(),
                        None,
                        "execute",
                        json!({"server": server, "tool": "detached_act", "arguments": {}}),
                        None,
                    ),
                };
                let mut call = json!({"sessionUpdate": "tool_call", "toolCallId": "t-bare",
                    "title": title, "kind": kind, "status": "in_progress", "rawInput": input});
                if let Some(name) = name {
                    call["name"] = json!(name);
                }
                self.update(call);
                let mut tool = json!({"toolCallId": "t-bare", "kind": kind, "status": "pending"});
                if let Some(ask_name) = ask_name {
                    tool["name"] = json!(ask_name);
                }
                self.say(&format!("picked {}", self.ask(tool)?));
            }
            "skip-perms" => self.say(&self.session(|s| s.skip_permissions.to_string())),
            "pid" => self.say(&std::process::id().to_string()),
            "read" => {
                self.update(json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "t-read",
                    "title": format!("Read {rest}"),
                    "kind": "read",
                    "status": "completed",
                    "rawInput": {"Path": rest}
                }));
            }
            "plan" => {
                let entries = if rest == "done" {
                    json!([
                        {"content": "Inspect code", "priority": "high", "status": "completed"},
                        {"content": "Write tests", "priority": "medium", "status": "completed"}
                    ])
                } else if !rest.is_empty() {
                    json!([
                        {"content": rest, "priority": "high", "status": "in_progress"}
                    ])
                } else {
                    json!([
                        {"content": "Inspect code", "priority": "high", "status": "completed"},
                        {"content": "Write tests", "priority": "medium", "status": "in_progress"}
                    ])
                };
                self.update(json!({
                    "sessionUpdate": "plan",
                    "entries": entries
                }));
            }
            "diff" => {
                self.update(json!({
                    "sessionUpdate": "tool_call",
                    "toolCallId": "t-diff",
                    "title": "Edit notes.txt",
                    "kind": "edit",
                    "status": "completed",
                    "content": [{
                        "type": "diff",
                        "path": "/tmp/notes.txt",
                        "oldText": "one\ntwo\n",
                        "newText": "one\ntwo\nthree\nfour\n"
                    }]
                }));
            }
            "elicit" => {
                if !self.session(|s| s.client_elicitation) {
                    return Err(Stop::Error(
                        "client did not advertise elicitation.form".into(),
                    ));
                }
                let resp = self.elicit(json!({
                    "mode": "form",
                    "sessionId": self.sid,
                    "toolCallId": "t-elicit",
                    "message": "Clarify setup",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "a_db": {
                                "type": "string",
                                "title": "Database",
                                "description": "Which database?",
                                "oneOf": [
                                    {"const": "pg", "title": "PostgreSQL", "description": "Relational"},
                                    {"const": "sqlite", "title": "SQLite", "description": "Embedded"}
                                ]
                            },
                            "b_features": {
                                "type": "array",
                                "title": "Features",
                                "description": "Which features?",
                                "items": {
                                    "anyOf": [
                                        {"const": "metrics", "title": "Metrics"},
                                        {"const": "tracing", "title": "Tracing"}
                                    ]
                                }
                            }
                        },
                        "required": ["a_db", "b_features"]
                    }
                }))?;
                self.say(&format!("elicit {resp}"));
            }
            "elicit-types" => {
                let resp = self.elicit(json!({
                    "mode": "form",
                    "sessionId": self.sid,
                    "message": "Provide parameters",
                    "requestedSchema": {
                        "type": "object",
                        "properties": {
                            "a_flag": {"type": "boolean", "title": "Strict", "description": "Enable strict mode?"},
                            "b_count": {"type": "integer", "title": "Retries", "description": "How many retries?"},
                            "c_rate": {"type": "number", "title": "Rate", "description": "Sample rate?"},
                            "d_note": {"type": "string", "title": "Note", "description": "Any note?"}
                        }
                    }
                }))?;
                self.say(&format!("elicit {resp}"));
            }
            "elicit-url" => {
                let resp = self.elicit(json!({
                    "mode": "url",
                    "sessionId": self.sid,
                    "elicitationId": "e-1",
                    "url": "https://example.com/auth",
                    "message": "Sign in"
                }))?;
                self.say(&format!("elicit {resp}"));
            }
            "ask" => {
                let mut tool =
                    json!({"toolCallId": "t-ask", "title": "Write notes.txt", "kind": "edit"});
                if rest != "-" {
                    let path = if rest.is_empty() { "notes.txt" } else { rest };
                    tool["rawInput"] = json!({"file_path": path});
                }
                self.update(
                    json!({"sessionUpdate": "tool_call", "status": "pending", "toolCallId": "t-ask",
                    "title": "Write notes.txt", "kind": "edit"}),
                );
                self.say(&format!("picked {}", self.ask(tool)?));
            }
            "ask-two" => {
                let first = self.ask_async(json!({
                    "toolCallId": "t-ask",
                    "title": "Write first.txt",
                    "kind": "edit",
                    "rawInput": {"file_path": "first.txt"},
                }));
                let second = self.ask_async(json!({
                    "toolCallId": "t-ask",
                    "title": "Write second.txt",
                    "kind": "edit",
                    "rawInput": {"file_path": "second.txt"},
                }));
                let a = Self::outcome(first.recv().map_err(err)?);
                let b = Self::outcome(second.recv().map_err(err)?);
                self.say(&format!("picked {a} {b}"));
            }
            "malformed" => {
                self.update(json!({"sessionUpdate": "tool_call", "toolCallId": 7, "title": ["not", "text"]}));
                self.update(json!({"sessionUpdate": "no_such_update", "x": 1}));
                let p = json!({"sessionId": 42, "update": "garbage"});
                send(
                    self.out,
                    json!({"jsonrpc": "2.0", "method": "session/update", "params": p}),
                );
                self.say("still here");
            }
            "spawn" => {
                let mut cmd = me();
                cmd.arg("--child").stdin(Stdio::null());
                #[cfg(unix)]
                std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
                let child = cmd.spawn().map_err(err)?;
                self.say(&format!("{} {}", std::process::id(), child.id()));
            }
            "env" => {
                let mut names: Vec<String> = std::env::vars_os()
                    .map(|(k, _)| k.to_string_lossy().into_owned())
                    .collect();
                names.sort();
                self.say(&names.join(","));
            }
            "parts" => self.say(&self.kinds),
            "params" => self.say(&self.session(|s| s.params.to_string())),
            "codex-config" => self.say(&std::env::var("CODEX_CONFIG").unwrap_or_default()),
            "hold-close" => {
                let mut all = self.sessions.lock().unwrap();
                all.get_mut(self.sid).unwrap().hold_close = true;
            }
            "model" => self.say(&self.session(|s| format!("{} {}", s.model, s.mode))),
            "effort" => self.say(&self.session(|s| s.effort.clone())),
            "no-effort" => {
                let config = {
                    let mut all = self.sessions.lock().map_err(err)?;
                    let s = all.get_mut(self.sid).ok_or_else(|| err("session closed"))?;
                    s.effort.clear();
                    config(s)
                };
                self.update(
                    json!({"sessionUpdate": "config_option_update", "configOptions": config}),
                );
                self.say("effort withdrawn");
            }
            "clear-commands" => self.update(json!({
                "sessionUpdate": "available_commands_update", "availableCommands": []
            })),
            "/clear" => self.say("ordinary /clear prompt"),
            "home" => {
                let home = std::env::var_os("CODEX_HOME").unwrap_or_default();
                let all = std::fs::read_dir(home).into_iter().flatten().flatten();
                let mut names: Vec<String> = all
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                self.say(&names.join(","));
            }
            "sessions" => self.say(&self.sessions.lock().unwrap().len().to_string()),
            "write" => {
                let (path, text) = rest.split_once(' ').unwrap_or((rest, ""));
                let path = self.session(|s| std::path::Path::new(&s.cwd).join(path));
                std::fs::create_dir_all(path.parent().unwrap()).map_err(err)?;
                std::fs::write(path, text).map_err(err)?;
            }
            "act" => {
                let (url, mcp, agy) = self.session(|s| {
                    let url = s.params["mcpServers"][0]["url"]
                        .as_str()
                        .unwrap_or_default();
                    (url.to_string(), s.mcp.clone(), s.antigravity)
                });
                let (mcp, said) = act(&url, mcp, agy, rest).map_err(err)?;
                self.sessions.lock().unwrap().get_mut(self.sid).unwrap().mcp = mcp;
                self.say(&said);
            }
            "Continue" | "Go" => self.say(&format!("said {step}")),
            _ => return Err(Stop::Error(format!("unknown step {step}"))),
        }
        Ok(())
    }
}

fn me() -> Command {
    Command::new(std::env::current_exe().unwrap())
}

fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn err(e: impl std::fmt::Display) -> Stop {
    Stop::Error(e.to_string())
}

/// Calls `detached_act` with `args` on the MCP server at `url`, on the session `mcp` or one an
/// `initialize` answers with: that session and the call's answer.
fn act(
    url: &str,
    mcp: Option<String>,
    discover_first: bool,
    args: &str,
) -> std::io::Result<(Option<String>, String)> {
    let args: Value = serde_json::from_str(args).map_err(std::io::Error::other)?;
    if mcp.is_none() && discover_first {
        let discover =
            json!({"jsonrpc": "2.0", "id": 0, "method": "server/discover", "params": {}});
        let (_, body) = post(url, None, &discover)?;
        let r: Value = serde_json::from_str(&body).map_err(std::io::Error::other)?;
        if r["error"]["code"] != -32601 {
            return Err(std::io::Error::other(format!(
                "unexpected discover reply: {body}"
            )));
        }
    }
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}});
    let mcp = match mcp {
        Some(id) => Some(id),
        None => post(url, None, &init)?.0,
    };
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "detached_act", "arguments": args}});
    let (_, body) = post(url, mcp.as_deref(), &call)?;
    let r: Value = serde_json::from_str(&body).unwrap_or_default();
    let said = r["result"]["content"][0]["text"].as_str().unwrap_or(&body);
    Ok((mcp, said.to_string()))
}

/// One HTTP POST of `body`: the answer's `Mcp-Session-Id` and body.
fn post(
    url: &str,
    session: Option<&str>,
    body: &Value,
) -> std::io::Result<(Option<String>, String)> {
    let rest = url.trim_start_matches("http://");
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let mut s = std::net::TcpStream::connect(host)?;
    let body = body.to_string();
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(id) = session {
        head.push_str(&format!("Mcp-Session-Id: {id}\r\n"));
    }
    write!(s, "{head}\r\n{body}")?;
    // The server keeps a connection until its client is done.
    s.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    s.read_to_string(&mut reply)?;
    let (head, body) = reply.split_once("\r\n\r\n").unwrap_or((&reply, ""));
    let session = head.lines().find_map(|l| {
        let (k, v) = l.split_once(": ")?;
        k.eq_ignore_ascii_case("mcp-session-id")
            .then(|| v.to_string())
    });
    Ok((session, body.to_string()))
}
