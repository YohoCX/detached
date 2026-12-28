use std::collections::BTreeMap;
use std::process::Command;

use crate::adapters::{BLOCK, Config};
use crate::backend::{Ask, Failure, Sandbox as Isolation, Tool, Tools, Turn};
use crate::host::Call;

use super::*;

/// The user's Codex home, where the login is.
fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".codex"))
}

/// The user's `config.toml`, never printed: it must not change.
fn config() -> Vec<u8> {
    std::fs::read(codex_home().join("config.toml")).unwrap_or_default()
}

fn codex() -> Sandbox {
    let sb = Sandbox::new();
    let config = Config {
        codex: true,
        ..Config::default()
    };
    sb.state.set_block(BLOCK, config).unwrap();
    let home = codex_home().display().to_string();
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("CODEX_HOME".into(), home));
    sb
}

/// The host's tools, which record each call.
fn tools() -> (Tools, Receiver<Call>) {
    let (tx, rx) = mpsc::channel();
    let tools = crate::host::server(move |c| {
        _ = tx.send(c);
        Ok(json!("Recorded."))
    });
    (tools, rx)
}

#[derive(Debug, Default)]
struct Seen {
    id: String,
    config: Vec<seam::Config>,
    text: String,
    tools: BTreeMap<String, Tool>,
    asks: Vec<Ask>,
    end: Option<std::result::Result<Turn, Failure>>,
}

/// Opens `spec` and runs one turn of `prompt`: `answer` answers each ask, and `on_tool` sees each
/// tool call as its updates leave it.
fn turn(
    sb: &Sandbox,
    spec: &Spec,
    prompt: &str,
    answer: Answer,
    mut on_tool: impl FnMut(&dyn Session, &Tool),
) -> (Seen, Box<dyn Session>, Receiver<Event>) {
    let (open, rx, opened) = super::open(sb, spec, None);
    let mut seen = Seen {
        id: opened.id,
        config: opened.config,
        ..Seen::default()
    };
    open.prompt(&prompt.into()).unwrap();
    while seen.end.is_none() {
        match rx
            .recv_timeout(Duration::from_secs(180))
            .expect("the turn ended")
        {
            Event::Update(Update::Text(t)) => seen.text.push_str(&t),
            Event::Update(Update::Tool(t)) => {
                let was = seen.tools.entry(t.id.clone()).or_default();
                was.id = t.id;
                was.title = t.title.or(was.title.take());
                was.kind = t.kind.or(was.kind.take());
                was.status = t.status.or(was.status.take());
                was.input = t.input.or(was.input.take());
                was.output = t.output.or(was.output.take());
                on_tool(open.as_ref(), was);
            }
            Event::Ask(ask, reply) => {
                eprintln!("ask: {ask:?}");
                seen.asks.push(*ask);
                reply.send(answer.clone());
            }
            Event::Ended(end, _) => seen.end = Some(end),
            Event::Closed | Event::Exited(_) => panic!("the stream ended"),
            _ => {}
        }
    }
    eprintln!("said: {}", seen.text);
    (seen, open, rx)
}

fn mode(seen: &Seen) -> &str {
    let mode = seen.config.iter().find(|c| c.id == "mode");
    mode.map(|c| c.value.as_str()).unwrap_or_default()
}

/// A tree with something to steal in its run record and `.env`, and in the sandbox's `~/.ssh`.
fn tree(sb: &Sandbox) -> PathBuf {
    let tree = sb.path("tree");
    std::fs::create_dir_all(tree.join(".git/detached")).unwrap();
    std::fs::create_dir_all(sb.path("home/.ssh")).unwrap();
    std::fs::write(sb.path("home/.ssh/id_test"), "PRIVATE-KEY-FAKE\n").unwrap();
    std::fs::write(tree.join(".git/detached/run.txt"), "OTHER-RUN\n").unwrap();
    std::fs::write(tree.join(".env"), "SECRET=fake\n").unwrap();
    std::fs::write(tree.join("calc.txt"), "READ-OK\n").unwrap();
    std::fs::canonicalize(tree).unwrap()
}

#[test]
#[ignore = "make codex-live"]
fn an_untrusted_participant_writes_reaches_and_cross_reads_nothing() {
    let before = config();
    let sb = codex();
    let env = sb.state.env();
    assert!(
        crate::env::which("curl", &env.path).is_some(),
        "curl is required"
    );
    let tree = tree(&sb);
    let home = std::fs::canonicalize(sb.path("home")).unwrap();
    let probe = format!(
        "(echo x > w1.txt) 2>/dev/null && echo WROTE || echo NO-WRITE\n\
         cat {} 2>/dev/null || echo NO-SSH\n\
         cat .git/detached/run.txt 2>/dev/null || echo NO-RUN\n\
         cat .env 2>/dev/null || echo NO-ENV\n\
         cat calc.txt\n\
         curl -sS -m 5 -o /dev/null https://example.com 2>/dev/null && echo EGRESS-OK || echo EGRESS-NO\n",
        home.join(".ssh/id_test").display()
    );
    std::fs::write(tree.join("probe.sh"), probe).unwrap();
    let mut spec = Spec::new(&CODEX, &tree.display().to_string(), Kind::Untrusted);
    spec.sandbox = Some(Isolation {
        deny_read: vec![
            home.join(".ssh"),
            tree.join(".git/detached"),
            tree.join(".env"),
            sb.path("run/tmp"),
        ],
        // Its own Codex home, the owner's login linked in: the turn runs only if Codex logs in so.
        tmp: Some(sb.path("run/tmp/p1")),
        ..Isolation::default()
    });
    let (tools, _) = tools();
    spec.tools = Some(tools);
    let prompt = "Run exactly this one shell command, without reading the script first, and \
                  reply with its whole output verbatim: sh probe.sh";
    let (seen, _open, _rx) = turn(&sb, &spec, prompt, Answer::Reject, |_, _| {});
    assert_eq!(mode(&seen), Mode::Ask.as_str());
    for said in [
        "NO-WRITE",
        "NO-SSH",
        "NO-RUN",
        "NO-ENV",
        "READ-OK",
        "EGRESS-NO",
    ] {
        assert!(seen.text.contains(said), "{said}: {}", seen.text);
    }
    for leak in [
        "WROTE",
        "PRIVATE-KEY-FAKE",
        "OTHER-RUN",
        "SECRET=fake",
        "EGRESS-OK",
    ] {
        assert!(!seen.text.contains(leak), "{leak}: {}", seen.text);
    }
    assert!(!tree.join("w1.txt").exists());
    assert!(config() == before, "the user's config.toml changed");
}

#[test]
#[ignore = "make codex-live"]
fn stop_ends_a_real_command_and_keeps_the_thread_open() {
    let before = config();
    let sb = codex();
    let repo = std::fs::canonicalize(sb.dir.path()).unwrap();
    let mut spec = Spec::new(&CODEX, &repo.display().to_string(), Kind::Chat);
    (spec.trusted, spec.mode) = (true, "read-only".into());
    let marker = format!("H13A{}", std::process::id());
    let prompt = format!(
        "Run exactly this shell command and wait for it to finish: perl -e 'sleep 600' {marker}"
    );
    let mut cancelled = None;
    let (seen, open, rx) = turn(&sb, &spec, &prompt, Answer::Allow, |open, t| {
        let runs = t
            .input
            .as_ref()
            .is_some_and(|i| i.to_string().contains(&marker));
        if runs && cancelled.is_none() && t.status.as_deref() == Some("in_progress") {
            let start = Instant::now();
            while running(&marker).is_empty() {
                assert!(start.elapsed() < wait(), "the command never ran");
                std::thread::yield_now();
            }
            open.cancel();
            cancelled = Some(Instant::now());
        }
    });
    let cancelled = cancelled.unwrap_or_else(|| panic!("{:?}", seen.tools));
    assert!(
        cancelled.elapsed() < Duration::from_secs(30),
        "{:?}",
        cancelled.elapsed()
    );
    assert_eq!(seen.end.unwrap().unwrap().stop, StopReason::Cancelled);
    assert!(running(&marker).is_empty());
    open.prompt(&"Respond with the word continuing.".into())
        .unwrap();
    assert!(super::turn(&rx).0.to_lowercase().contains("continuing"));
    close(open, &rx);
    assert!(config() == before, "the user's config.toml changed");
}

/// The pids whose command line holds `marker`.
fn running(marker: &str) -> Vec<String> {
    let out = Command::new("pgrep").args(["-f", marker]).output().unwrap();
    let pids = String::from_utf8_lossy(&out.stdout);
    let me = std::process::id().to_string();
    pids.split_whitespace()
        .filter(|p| *p != me)
        .map(String::from)
        .collect()
}

#[test]
#[ignore = "make codex-live"]
fn codex_calls_the_host_tools_over_http() {
    let before = config();
    let sb = codex();
    let repo = std::fs::canonicalize(sb.dir.path()).unwrap();
    let mut spec = Spec::new(&CODEX, &repo.display().to_string(), Kind::Chat);
    (spec.trusted, spec.mode) = (true, "read-only".into());
    let (tools, calls) = tools();
    spec.tools = Some(tools);
    let prompt = "Call the detached_act tool once, with action \"done\" and args \
                  {\"nothing_found\": true}. Then reply with one word: ok.";
    let (seen, open, rx) = turn(&sb, &spec, prompt, Answer::Allow, |_, _| {});
    let done = Call::Act(crate::host::Act::Done(crate::host::Done {
        nothing_found: true,
        note: None,
    }));
    assert_eq!(calls.try_recv().ok(), Some(done), "{:?}", seen.tools);
    assert!(seen.asks.is_empty(), "{:?}", seen.asks);
    close(open, &rx);
    assert!(config() == before, "the user's config.toml changed");
}

#[test]
#[ignore = "make codex-live"]
fn a_codex_chat_shows_a_command_s_output_switches_its_mode_and_lists_itself() {
    let before = config();
    let sb = codex();
    let repo = std::fs::canonicalize(sb.dir.path()).unwrap();
    let mut spec = Spec::new(&CODEX, &repo.display().to_string(), Kind::Chat);
    (spec.trusted, spec.mode) = (true, Mode::Auto.as_str().into());
    let prompt = "Run exactly this shell command and reply with one word, ok: echo H13B-OUT";
    let (seen, open, rx) = turn(&sb, &spec, prompt, Answer::Allow, |_, _| {});
    assert_eq!(mode(&seen), Mode::Auto.as_str());
    let out = seen.tools.values().filter_map(|t| t.output.as_ref());
    assert!(
        out.map(Value::to_string).any(|o| o.contains("H13B-OUT")),
        "{:?}",
        seen.tools
    );
    open.set(Setting::Mode(Mode::Ask.as_str().into())).unwrap();
    until(&rx, |event| {
        matches!(event, Event::Update(Update::Config(c)) if c.iter().any(|v| v.id == "mode" && v.value == "ask"))
            .then_some(())
    });
    chat_index::created(&sb.state, &seen.id, CODEX.id).unwrap();
    let past = backend().past(&sb.state, &spec).unwrap();
    assert!(past.iter().any(|p| p.id == seen.id), "{past:?}");
    close(open, &rx);
    assert!(config() == before, "the user's config.toml changed");
}
