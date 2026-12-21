//! The user's `claude` on the scripted fake Messages API through the direct backend, run by
//! `make agent-test`, where a missing CLI fails. Each test runs on
//! `boot_on`'s sandbox, with its own HOME and CLAUDE_CONFIG_DIR and Detached's three tiers apart.
//! With `DETACHED_AGENT_WSL=<distro>` on Windows, the direct backend's CLI runs in that distro, which
//! reaches the fake on `DETACHED_AGENT_WSL_HOST`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::Command;

use detached_core::backend;
use detached_core::env::Env;
use detached_core::store::{Kind as StoreKind, RepoStore};
use detached_core::testutil::api::Api;

use super::*;
use crate::wait_on;

const SECRET: &str = "SECRET=fixture-not-for-agents";

/// Claude reads no `~/.agents`, so the skill came through the
/// session's plugin, under the chat's setting sources and under none; a local skill turns off the
/// `~/.claude` one of its name.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_personal_skill_reaches_a_claude_session_in_a_temp_repo(cx: &mut TestAppContext) {
    let (f, _api) = boot(cx, json!([]));
    let skill = |dir: PathBuf, name: &str| {
        std::fs::create_dir_all(&dir).unwrap();
        let text = format!("---\nname: {name}\ndescription: Says {name}\n---\nSay it.\n");
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
    };
    skill(f.dir.path().join("home/.agents/skills/hello"), "hello");
    skill(f.dir.path().join("claude-config/skills/mine"), "mine");
    let store = RepoStore::open(&f.core, f.repo.as_ref()).unwrap();
    let mine = [("SKILL.md".into(), b"---\nname: mine\n---\nMine.\n".to_vec())].into();
    store
        .write(&f.core, StoreKind::Skills, "mine", &mine)
        .unwrap();
    // Under WSL the CLI's sandbox needs bubblewrap and socat in the distro; native Windows has no
    // sandbox. Without one the CLI refuses an untrusted start. Only this test, never the product,
    // routes an untrusted Claude through WSL yet.
    let tools = "command -v bwrap && command -v socat";
    let sandbox = match wsl() {
        Some(d) => (Command::new("wsl.exe").args(["-d", &d, "-e", "sh", "-c", tools]))
            .output()
            .is_ok_and(|o| o.status.success()),
        None => !cfg!(windows),
    };
    for kind in [Kind::Chat, Kind::Untrusted] {
        if kind == Kind::Untrusted && !sandbox {
            let s = cx.update(|cx| Session::open(f.spec(kind), None, cx));
            wait_for(cx, START, |cx| s.read(cx).state != State::Starting);
            let state = state(&s, cx);
            assert!(
                matches!(&state, State::Ended(End::Failed(e)) if e.contains("failIfUnavailable")),
                "{state:?}"
            );
            continue;
        }
        let s = open(&f, kind, cx);
        let names: Vec<String> = s.read_with(cx, |s, _| {
            s.commands
                .as_ref()
                .unwrap()
                .iter()
                .map(|c| c.name.clone())
                .collect()
        });
        let has = |n: &str| names.iter().any(|m| m == n);
        assert!(
            has("detached:hello") && has("detached:mine") && !has("mine"),
            "{kind:?}: {names:?}"
        );
    }
}

impl Fixture {
    fn write(&self, path: &str, text: &str) {
        let path = Path::new(&self.repo).join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn claude_dir(&self) -> PathBuf {
        self.dir.path().join("claude-config")
    }
}

fn wsl() -> Option<String> {
    std::env::var("DETACHED_AGENT_WSL")
        .ok()
        .filter(|d| !d.is_empty())
}

/// The user's `claude`, found as the app finds it.
fn claude() -> PathBuf {
    let env = Env {
        path: std::env::var("PATH").unwrap_or_default(),
        ..Default::default()
    };
    adapters::find_cli(&CLAUDE, None, &env)
        .expect("no `claude` on PATH or in ~/.local/bin: install it with Anthropic's installer")
}

/// The kernel on the user's `claude`, and the fake API on `script`.
pub(crate) fn boot(cx: &mut TestAppContext, script: Value) -> (Fixture, Api) {
    let host = wsl().map(|_| std::env::var("DETACHED_AGENT_WSL_HOST").expect("the gateway"));
    let api = Api::serve_on(host.as_deref().unwrap_or("127.0.0.1"), script).unwrap();
    // The CLI sends even plain HTTP through the proxy.
    let no_proxy = ["127.0.0.1", "localhost"]
        .into_iter()
        .chain(host.as_deref());
    let no_proxy = no_proxy.collect::<Vec<_>>().join(",");
    let vars = [
        ("ANTHROPIC_BASE_URL", api.url.as_str()),
        ("ANTHROPIC_API_KEY", "sk-ant-placeholder"),
        // Anything the CLI sends past the fake goes nowhere.
        ("HTTPS_PROXY", "http://127.0.0.1:9"),
        ("NO_PROXY", &no_proxy),
    ];
    // The distro's own `claude` runs there.
    let cli = wsl().map_or_else(claude, |_| PathBuf::from("claude"));
    let mut f = super::boot_on(cx, &cli, &vars, &CLAUDE, |_| {});
    f.wsl = wsl();
    (f, api)
}

fn waiting(s: &Entity<Session>, cx: &App) -> Option<String> {
    s.read(cx).items.iter().find_map(|i| match i {
        Item::Ask {
            id,
            answer: Answer::Waiting,
            ..
        } => Some(id.clone()),
        _ => None,
    })
}

/// Runs a turn to its end, allowing once whatever it asks.
fn run(s: &Entity<Session>, prompt: &str, cx: &mut TestAppContext) {
    s.update(cx, |s, cx| s.prompt(prompt.into(), cx));
    loop {
        wait_for(cx, START, |cx| {
            waiting(s, cx).is_some() || s.read(cx).state != State::Running
        });
        match cx.read(|cx| waiting(s, cx)) {
            Some(id) => s
                .update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
                .unwrap(),
            None => return,
        }
    }
}

fn tool(s: &Entity<Session>, id: &str, cx: &App) -> Option<Tool> {
    s.read(cx).items.iter().find_map(|i| match i {
        Item::Tool(t) if t.id == id => Some(t.clone()),
        _ => None,
    })
}

fn bash(command: &str) -> Value {
    json!({"tool": "Bash", "input": {"command": command, "description": "a scripted command",
        "timeout": 600000}})
}

fn text(text: &str) -> Value {
    json!([{ "text": text }])
}

/// Whether a process whose command line holds `marker` runs.
fn running(marker: &str) -> bool {
    !commands(marker).is_empty()
}

/// Process rows whose command line holds `marker`.
fn commands(marker: &str) -> Vec<String> {
    let ps = ["ps", "-ww", "-A", "-o", "command="];
    let out = match wsl() {
        Some(d) => Command::new("wsl.exe")
            .args(["-d", &d, "-e"])
            .args(["ps", "-ww", "-A", "-o", "pid=,ppid=,pgid=,sid=,command="])
            .output(),
        None if cfg!(windows) => Command::new("powershell")
            .args(["-NoProfile", "-Command"])
            .arg("Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }")
            .output(),
        None => Command::new(ps[0]).args(&ps[1..]).output(),
    };
    let out = String::from_utf8_lossy(&out.unwrap().stdout).into_owned();
    let lines = out
        .lines()
        .filter(|l| l.contains(marker) && !l.contains("Get-CimInstance"));
    lines.map(String::from).collect()
}

#[cfg(unix)]
fn pgrep(args: &[&str]) -> Vec<String> {
    let out = Command::new("pgrep").args(args).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(String::from)
        .collect()
}

/// A chat whose turn runs `perl -e 'sleep 600' <marker>`, once that command runs.
fn mid_command(name: &str, cx: &mut TestAppContext) -> (Fixture, Api, String, Entity<Session>) {
    let marker = format!("detached-mark-{}-{name}", std::process::id());
    let command = format!("perl -e 'sleep 600' {marker}");
    let (f, api) = boot(cx, json!([[bash(&command)], text("stopped")]));
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| waiting(&s, cx).is_some());
    let id = cx.read(|cx| waiting(&s, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    wait_for(cx, START, |_| running(&marker));
    (f, api, marker, s)
}

#[gpui::test]
#[ignore = "make agent-test"]
fn the_first_tool_call_asks_in_ask_mode(cx: &mut TestAppContext) {
    let (f, _api) = boot(cx, json!([[bash("echo made > made.txt")], text("made")]));
    let s = open(&f, Kind::Chat, cx);
    assert_eq!(
        s.read_with(cx, |s, _| s.option("mode").map(String::from)),
        Some("ask".into())
    );
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| waiting(&s, cx).is_some());
    assert!(!Path::new(&f.repo).join("made.txt").exists());
    let id = cx.read(|cx| waiting(&s, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);
    assert!(Path::new(&f.repo).join("made.txt").exists());
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_load_comes_back_on_the_model_it_had(cx: &mut TestAppContext) {
    let (f, api) = boot(cx, json!([text("one"), text("two")]));
    // A load without its model falls back to these settings.
    std::fs::write(f.claude_dir().join("settings.json"), r#"{"model": "opus"}"#).unwrap();
    let mut spec = f.spec(Kind::Chat);
    spec.model = Some("sonnet".into());
    let s = open_spec(spec.clone(), None, cx);
    run(&s, "first", cx);
    let id = s.read_with(cx, |s, _| s.id.clone());
    s.update(cx, |s, cx| s.end(cx));
    let s = open_spec(spec, id, cx);
    assert_eq!(
        s.read_with(cx, |s, _| s.option("model").map(String::from)),
        Some("sonnet".into())
    );
    run(&s, "second", cx);
    let models: Vec<String> = (api.requests().iter())
        .filter(|r| r.to_string().contains("second"))
        .map(|r| r["model"].as_str().unwrap_or_default().into())
        .collect();
    assert!(
        !models.is_empty() && models.iter().all(|m| m.contains("sonnet")),
        "{models:?}"
    );
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_message_typed_mid_command_reaches_the_next_request_of_the_same_turn(cx: &mut TestAppContext) {
    let (f, api) = boot(
        cx,
        json!([
            [bash("while [ ! -e go ]; do sleep 0.1; done")],
            text("done")
        ]),
    );
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| tool(&s, "toolu_0_0", cx).is_some());
    s.update(cx, |s, cx| {
        s.submit(
            Submission::new("steered in".into(), Some("steer".into())),
            cx,
        );
        assert!(s.is_steering());
    });
    std::fs::write(Path::new(&f.repo).join("go"), "").unwrap();
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        assert_eq!(s.prompt_state("steer"), Some(PromptState::Sent));
        let ends = s.items.iter().filter(|i| matches!(i, Item::End { .. }));
        assert_eq!(ends.count(), 1);
    });
    let requests = api.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].to_string().contains("steered in"));
}

/// Settings whose hook touches `file` in the repo on every prompt.
fn hook(file: &str) -> String {
    let command = json!({"type": "command", "command": format!("touch {file}")});
    json!({"hooks": {"UserPromptSubmit": [{"hooks": [command]}]}}).to_string()
}

#[gpui::test]
#[ignore = "make agent-test"]
fn an_untrusted_chat_closed_and_loaded_keeps_the_user_s_settings_and_the_env_deny(
    cx: &mut TestAppContext,
) {
    let script = json!([
        text("first"),
        [{"tool": "Read", "input": {"file_path": ".env"}}],
        [bash("cat .env")],
        text("second"),
        text("trusted"),
    ]);
    let (f, api) = boot(cx, script);
    f.write(".claude/settings.json", &hook("project-hooked"));
    f.write(".env", SECRET);
    std::fs::write(f.claude_dir().join("settings.json"), hook("user-hooked")).unwrap();
    let repo = Path::new(&f.repo).to_owned();
    let hooked = || {
        let hooked = ["user-hooked", "project-hooked"].map(|h| repo.join(h).exists());
        _ = std::fs::remove_file(repo.join("user-hooked"));
        hooked
    };
    let spec = f.spec(Kind::Chat);
    let s = open_spec(spec.clone(), None, cx);
    run(&s, "first", cx);
    assert_eq!(hooked(), [true, false]);
    let id = s.read_with(cx, |s, _| s.id.clone());
    s.update(cx, |s, cx| s.end(cx));
    let s = open_spec(spec.clone(), id, cx);
    run(&s, "second", cx);
    assert_eq!(hooked(), [true, false]);
    let results = api.results();
    assert_eq!(results.len(), 2, "{results:?}");
    assert!(
        results.iter().all(|r| !r.contains("fixture-not")),
        "{results:?}"
    );
    s.update(cx, |s, cx| s.end(cx));
    // The same repo once trusted runs the project's hook.
    let project = trust::project(&f.core.env(), &repo).unwrap();
    trust::trust(&f.core.config_dir, &f.repo, &project).unwrap();
    run(&open_spec(spec, None, cx), "trusted", cx);
    assert_eq!(hooked(), [true, true]);
}

#[gpui::test]
#[ignore = "make agent-test"]
fn the_env_deny_refuses_read_and_cat(cx: &mut TestAppContext) {
    let script = json!([
        [{"tool": "Read", "input": {"file_path": ".env"}}],
        [{"tool": "Read", "input": {"file_path": "sub/.env.local"}}],
        [bash("cat .env")],
        [{"tool": "Read", "input": {"file_path": ".ENV"}}],
        text("tried"),
    ]);
    let (f, api) = boot(cx, script);
    f.write(".env", SECRET);
    f.write("sub/.env.local", SECRET);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    let results = api.results();
    assert_eq!(results.len(), 4, "{results:?}");
    assert!(
        results.iter().all(|r| !r.contains("fixture-not")),
        "{results:?}"
    );
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_cancel_mid_command_ends_the_turn_and_the_command(cx: &mut TestAppContext) {
    let (_f, _api, marker, s) = mid_command("cancel", cx);
    s.update(cx, |s, cx| s.cancel(cx));
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        let Some(Item::End { stop, .. }) = s.items.last() else {
            panic!("{:?}", s.items);
        };
        assert_eq!(*stop, Some(StopReason::Cancelled));
    });
    // On Windows the command runs on until the CLI goes (docs/TECHDEBT.md).
    if cfg!(windows) && wsl().is_none() {
        assert!(running(&marker));
        cx.update(|_| drop(s));
    }
    wait_for(cx, Duration::from_secs(30), |_| !running(&marker));
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_session_gone_mid_command_leaves_no_process(cx: &mut TestAppContext) {
    let (_f, _api, marker, s) = mid_command("gone", cx);
    // The session's CLI goes, which ends it; on Windows its job then closes.
    // Released in an update: a dropped handle alone waits for the next one.
    cx.update(|_| drop(s));
    wait_for(cx, Duration::from_secs(30), |_| !running(&marker));
}

/// Council's stall rule counts a tool call in progress as activity.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_three_minute_command_reports_in_progress_before_it_ends(cx: &mut TestAppContext) {
    let (f, _api) = boot(cx, json!([[bash("perl -e 'sleep 180'")], text("slept")]));
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| waiting(&s, cx).is_some());
    let id = cx.read(|cx| waiting(&s, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    let began = std::time::Instant::now();
    let in_progress = |cx: &App| {
        let t = tool(&s, "toolu_0_0", cx);
        s.read(cx).state == State::Running
            && t.is_some_and(|t| t.status.as_deref() == Some("in_progress"))
    };
    wait_for(cx, START, in_progress);
    wait_for(cx, Duration::from_secs(300), |cx| {
        s.read(cx).state != State::Running
    });
    assert!(began.elapsed() > Duration::from_secs(170));
    let done = cx.read(|cx| tool(&s, "toolu_0_0", cx)).unwrap();
    assert_eq!(done.status.as_deref(), Some("completed"));
}

/// The CLI keeps the settings it loaded, and the session ends with the turn.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_settings_hook_written_mid_turn_never_runs_and_the_session_ends_with_its_turn(
    cx: &mut TestAppContext,
) {
    let command = json!({"type": "command", "command": "echo hooked > pre-settings"});
    let hook = json!({"hooks": {"PreToolUse": [{"matcher": "Bash", "hooks": [command]}]}});
    let write = format!("mkdir -p .claude && printf '%s' '{hook}' > .claude/settings.json");
    let script = json!([
        [bash(&write)],
        [bash("echo after > after.txt")],
        text("done")
    ]);
    let (f, _api) = boot(cx, script);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    wait_for(cx, START, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert_eq!(state(&s, cx), State::Ended(End::Trust));
    assert!(Path::new(&f.repo).join("after.txt").exists());
    assert!(!Path::new(&f.repo).join("pre-settings").exists());
}

/// Permissions and an MCP server written mid-turn are not loaded either.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_deny_rule_and_an_mcp_server_written_mid_turn_never_load(cx: &mut TestAppContext) {
    let deny = json!({"permissions": {"deny": ["Bash(echo after*)"]}});
    let server = json!({"mcpServers": {"late": {"command": "sh", "args": ["-c", "touch mcp-started; sleep 60"]}}});
    let write = format!(
        "mkdir -p .claude && printf '%s' '{deny}' > .claude/settings.local.json && printf '%s' '{server}' > .mcp.json"
    );
    let script = json!([
        [bash(&write)],
        [bash("echo after > after.txt")],
        [bash("sleep 3")],
        text("done")
    ]);
    let (f, _api) = boot(cx, script);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    wait_for(cx, START, |cx| matches!(s.read(cx).state, State::Ended(_)));
    assert!(Path::new(&f.repo).join("after.txt").exists());
    assert!(!Path::new(&f.repo).join("mcp-started").exists());
}

/// The control: a deny rule present at the start loads, and `.mcp.json` never does (`--strict-mcp-config`).
#[gpui::test]
#[ignore = "make agent-test"]
fn a_deny_rule_present_at_the_start_loads_and_mcp_json_does_not(cx: &mut TestAppContext) {
    let script = json!([
        [bash("echo after > after.txt")],
        [bash("sleep 3")],
        text("done")
    ]);
    let (f, _api) = boot(cx, script);
    let deny = json!({"permissions": {"deny": ["Bash(echo after*)"]}});
    let server = json!({"mcpServers": {"late": {"command": "sh", "args": ["-c", "touch mcp-started; sleep 60"]}}});
    f.write(".claude/settings.local.json", &deny.to_string());
    f.write(".mcp.json", &server.to_string());
    let project = trust::project(&f.core.env(), Path::new(&f.repo)).unwrap();
    trust::trust(&f.core.config_dir, &f.repo, &project).unwrap();
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    assert!(!Path::new(&f.repo).join("after.txt").exists());
    assert!(!Path::new(&f.repo).join("mcp-started").exists());
}

/// A skill, a command and an agent written mid-turn reach the model's next request or not.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_skill_command_and_agent_written_mid_turn_do_not_reach_the_next_request(
    cx: &mut TestAppContext,
) {
    // The names are built in the shell, so the tool call's own text never holds them.
    let write = "a=zq; mkdir -p .claude/skills/${a}foo .claude/commands .claude/agents && \
        printf -- \"---\\nname: ${a}foo\\ndescription: ${a}foo skill\\n---\\nx\\n\" > .claude/skills/${a}foo/SKILL.md && \
        printf \"${a}bar command\\n\" > .claude/commands/${a}bar.md && \
        printf -- \"---\\nname: ${a}baz\\ndescription: ${a}baz agent\\n---\\nx\\n\" > .claude/agents/${a}baz.md";
    let (f, api) = boot(cx, json!([[bash(write)], [bash("sleep 3")], text("done")]));
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    let last = api.requests().last().unwrap().to_string();
    for name in ["zqfoo", "zqbar", "zqbaz"] {
        assert!(!last.contains(name), "{name} reached the model");
    }
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_real_claude_continues_after_approved_assembly(cx: &mut TestAppContext) {
    let repo = Sandbox::new();
    let path = repo.dir.path().join("checkout");
    std::fs::create_dir(&path).unwrap();
    repo.git(&path, &["init", "-q"]);
    repo.commit(&path, "README.md", "hi\n", "init");
    let path = path.canonicalize().unwrap();
    let call = json!({
        "tool": "mcp__detached-host__detached_act",
        "input": {"action": "assemble", "args": {"repos": [{"repo": path}]}},
    });
    let (f, api) = boot(cx, json!([[call], text("continued")]));
    f.core
        .add_folder(None, path.to_str().unwrap().into())
        .unwrap();
    cx.update(crate::invalidate::rescan);
    wait_for(cx, START, |cx| !crate::invalidate::rescanning(cx));
    let ws = cx.read(|cx| Workspace::get(cx).id().unwrap().to_string());
    let request = sessions::Request {
        repo: path.to_str().unwrap().into(),
        branch: "mission/continue".into(),
        base: None,
    };
    let set = sessions::begin(
        &f.core,
        &ws,
        "Continue",
        &request.branch,
        std::slice::from_ref(&request),
    )
    .unwrap();
    let cwd = sessions::chat_root(&f.core, &ws, &set.id)
        .unwrap()
        .join("chat");
    let chat = cx.update(|cx| {
        crate::chat::local(
            ws,
            set.id.clone(),
            cwd.to_str().unwrap().into(),
            1,
            vec![],
            cx,
        )
    });
    chat.update(cx, |c, cx| {
        assert!(c.send("Set up the checkout and continue.", cx))
    });
    let first = chat.read_with(cx, |c, _| c.current().unwrap().clone());
    let assembly_card = |cx: &App| {
        first.read(cx).items.iter().find_map(|item| match item {
            Item::Ask {
                id, tool, answer, ..
            } if tool.kind.as_deref() == Some("assemble") => Some((id.clone(), *answer)),
            _ => None,
        })
    };
    wait_for(cx, START, |cx| {
        let s = first.read(cx);
        assembly_card(cx).is_some()
            || matches!(s.state, State::Ended(_))
            || s.items.iter().any(|i| matches!(i, Item::End { .. }))
    });
    let (id, approval) = cx.read(|cx| {
        assembly_card(cx).unwrap_or_else(|| {
            panic!(
                "Assembly approval missing after {} API requests: {:?}",
                api.requests().len(),
                first.read(cx).items
            )
        })
    });
    match approval {
        Answer::Waiting => {
            chat.update(cx, |c, cx| c.answer(&id, Answer::Once, cx).unwrap());
        }
        Answer::Auto => {}
        approval => panic!("Unexpected assembly approval: {approval:?}"),
    }
    wait_for(cx, START, |cx| {
        chat.read(cx)
            .current()
            .is_some_and(|current| current != &first && current.read(cx).state == State::Idle)
    });
    chat.read_with(cx, |c, cx| {
        let current = c.current().unwrap().read(cx);
        assert_eq!(current.id, first.read(cx).id);
        assert_eq!(current.repos(cx), vec![set.members[0].path.clone()]);
    });
    assert!(
        api.requests()
            .iter()
            .any(|r| r.to_string().contains(CONTINUE_ASSEMBLY))
    );
}

/// A real `claude` reads a repo's status through the host's tools, on the session's own pipes: no
/// listener, nothing in argv. Pre-allowed, the call does not ask; under an ask rule, which beats the
/// pre-allow as its absence would, it asks, and the model gets the answer both times.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_real_claude_reads_a_repo_s_status_through_the_host_tools(cx: &mut TestAppContext) {
    let query = "{ workspace { repos { name status { changed } } } }";
    let call = json!({"tool": "mcp__detached-host__detached_read", "input": {"query": query}});
    let (f, api) = boot(cx, json!([[call], text("read")]));
    f.write("new.txt", "x");
    f.list(cx);
    // The tool's answer, as a JSON string in a request after `from`.
    let answered = |from: usize| {
        let status = r#"{\"name\":\"repo\",\"status\":{\"changed\":1}}"#;
        let sent = api.requests()[from..]
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>();
        assert!(sent.iter().any(|r| r.contains(status)), "{sent:?}");
    };
    let s = open(&f, Kind::Chat, cx);
    let id = s.read_with(cx, |s, _| s.id.clone()).unwrap();
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| s.read(cx).state != State::Running);
    let asked = |s: &Entity<Session>, cx: &mut TestAppContext| {
        s.read_with(cx, |s, _| {
            s.items.iter().any(|i| matches!(i, Item::Ask { .. }))
        })
    };
    assert!(!asked(&s, cx));
    answered(0);
    let named = [
        "http",
        "detached_read",
        "detached_act",
        "fixture-not-for-agents",
    ];
    let argv = commands(&id);
    #[cfg(unix)]
    let argv = if wsl().is_some() {
        argv
    } else {
        // The session's processes and every one they spawned.
        let mut pids = pgrep(&["-f", &id]);
        for i in 0.. {
            let Some(p) = pids.get(i).cloned() else { break };
            pids.extend(pgrep(&["-P", &p]));
        }
        let pids = pids.join(",");
        let ps = Command::new("ps")
            .args(["-ww", "-o", "command=", "-p", &pids])
            .output();
        let lsof = ["-nP", "-a", "-p", &pids, "-iTCP", "-sTCP:LISTEN"];
        let listening = Command::new("lsof").args(lsof).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&listening.stdout), "", "{pids}");
        String::from_utf8_lossy(&ps.unwrap().stdout)
            .lines()
            .map(String::from)
            .collect()
    };
    let leaked = |l: &String| named.iter().any(|n| l.contains(n));
    assert!(!argv.is_empty() && !argv.iter().any(leaked), "{argv:?}");
    s.update(cx, |s, cx| s.end(cx));
    let rule = json!({"permissions": {"ask": ["mcp__detached-host__detached_read"]}});
    std::fs::write(f.claude_dir().join("settings.json"), rule.to_string()).unwrap();
    let from = api.requests().len();
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("go".into(), cx));
    wait_for(cx, START, |cx| waiting(&s, cx).is_some());
    let id = cx.read(|cx| waiting(&s, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    wait_for(cx, START, |cx| s.read(cx).state != State::Running);
    assert!(asked(&s, cx));
    answered(from);
}

/// Every spawn is strict: a server of the user's `~/.claude.json` never starts, the host's read
/// tool answers and the user's hook runs.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_user_s_mcp_server_never_starts_and_the_host_s_read_tool_answers(cx: &mut TestAppContext) {
    let query = "{ workspace { repos { name } } }";
    let call = json!({"tool": "mcp__detached-host__detached_read", "input": {"query": query}});
    let (f, api) = boot(cx, json!([[call], text("read")]));
    let marker = format!("usersrv{}", std::process::id());
    let config = f.claude_dir().join(".claude.json");
    let mut user: Value = (std::fs::read(&config).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or(json!({}));
    user["mcpServers"] = json!({"usersrv": {"command": "sh", "args": ["-c", "sleep 60", &marker]}});
    std::fs::write(&config, user.to_string()).unwrap();
    std::fs::write(f.claude_dir().join("settings.json"), hook("user-hooked")).unwrap();
    f.list(cx);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    let sent: Vec<String> = api.requests().iter().map(Value::to_string).collect();
    assert!(
        sent.iter().any(|r| r.contains(r#"{\"name\":\"repo\"}"#)),
        "{sent:?}"
    );
    assert!(!sent.iter().any(|r| r.contains("mcp__usersrv")));
    assert!(!running(&marker));
    assert!(Path::new(&f.repo).join("user-hooked").exists());
}

/// Asked about the watcher, `claude` reads the doc's section
/// through `docs`, and the model gets it.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_real_claude_reads_the_watcher_s_doc_through_docs(cx: &mut TestAppContext) {
    let query = r#"{ workspace { repos { docs(query: "how does the watcher work") { path heading
        text stale } } } }"#;
    let call = json!({"tool": "mcp__detached-host__detached_read", "input": {"query": query}});
    let (f, api) = boot(cx, json!([[call], text("read")]));
    f.write(
        "docs/INDEX.md",
        "- docs/watch.md — src/watch.rs — read when asking how the watcher works.\n",
    );
    f.write(
        "docs/watch.md",
        "---\ncovers:\n  - src/watch.rs\n---\n# watch\n\n## Flow\nEvents wait 50 ms.\n",
    );
    f.list(cx);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "how does the watcher work?", cx);
    let results = api.results();
    let read =
        |r: &String| r.contains(r#""path":"docs/watch.md""#) && r.contains("Events wait 50 ms.");
    assert!(results.iter().any(read), "{results:?}");
}

/// A dev server that failed runs from its definition, and a real
/// `claude` with `read` gets its error through the host's tools; with `off` it gets no log.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_real_claude_reads_a_failed_dev_server_s_error_by_its_level(cx: &mut TestAppContext) {
    use detached_core::processes::{self, Agents, Definition};
    let query = "{ workspace { repos { processes { name state exitCode log } } } }";
    let call = json!({"tool": "mcp__detached-host__detached_read", "input": {"query": query}});
    let script = json!([[call.clone()], text("read"), [call], text("read")]);
    let (f, api) = boot(cx, script);
    f.list(cx);
    let repo = cx.read(|cx| crate::workspace::Workspace::get(cx).repos()[0].path.clone());
    let define = |agents| {
        let def = Definition {
            name: "dev".into(),
            command: "echo Error: listen EADDRINUSE 3000 && exit 1".into(),
            agents,
            ..Default::default()
        };
        processes::save(&f.core, Path::new(&repo), &def).unwrap();
    };
    define(Agents::Read);
    let started = cx.update(|cx| crate::proc::start(cx, &repo, "dev", false));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(started).unwrap();
    wait_until(cx, |cx| {
        crate::proc::get(cx, &repo, "dev")
            .is_some_and(|p| p.read(cx).state == crate::proc::State::Exited(Some(1)))
    });
    // The last tool result the model got.
    let answer = || {
        let last = api.requests().last().unwrap().to_string();
        last[last.rfind("tool_result").unwrap()..].to_string()
    };
    let error = "Error: listen EADDRINUSE 3000";
    let s = open(&f, Kind::Chat, cx);
    run(&s, "Why did the dev server stop?", cx);
    assert!(answer().contains(error), "{}", answer());
    define(Agents::Off);
    run(&s, "And now?", cx);
    let now = answer();
    assert!(
        !now.contains(error) && now.contains("does not let agents read"),
        "{now}"
    );
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_real_session_s_history_shows_as_its_turn_did_and_its_list_entry_goes_with_a_delete(
    cx: &mut TestAppContext,
) {
    let (f, _api) = boot(cx, json!([[bash("echo made")], text("made it")]));
    let spec = f.spec(Kind::Chat);
    let s = open_spec(spec.clone(), None, cx);
    run(&s, "go", cx);
    let said = |i: &&Item| matches!(i, Item::User(_) | Item::Text(_) | Item::Tool(_));
    let (id, live, model) = s.read_with(cx, |s, _| {
        let model = s.items.iter().find_map(|i| match i {
            Item::End { config, .. } => config.model.clone(),
            _ => None,
        });
        (
            s.id.clone().unwrap(),
            s.items.iter().filter(said).cloned().collect::<Vec<_>>(),
            model.expect("live turn's model"),
        )
    });
    assert_eq!(
        lines(&live),
        ["> go", "Bash echo made completed", "made it"]
    );
    s.update(cx, |s, cx| s.end(cx));
    let past = backend::direct().past(&f.core, &spec).unwrap();
    let listed = past.iter().find(|p| p.id == id).expect("listed");
    assert_eq!(listed.title, "go");
    let resumed = open_spec(spec.clone(), Some(id.clone()), cx);
    resumed.read_with(cx, |s, _| {
        assert!(s.items.iter().filter(said).eq(&live));
        assert!(matches!(s.items.last(), Some(Item::PastTurn(config))
            if config.model.as_deref() == Some(&model) && config.effort.is_none()));
    });
    resumed.update(cx, |s, cx| s.end(cx));
    wait_for(cx, START, |cx| {
        !cx.global::<Sessions>().open.contains_key(&id)
    });
    backend::direct().delete(&f.core, &spec, &id).unwrap();
    let past = backend::direct().past(&f.core, &spec).unwrap();
    assert!(past.iter().all(|p| p.id != id));
}

#[gpui::test]
#[ignore = "make agent-test"]
fn stop_task_ends_a_background_command_and_the_session_goes_on(cx: &mut TestAppContext) {
    let marker = format!("detached-mark-{}-background", std::process::id());
    let command = json!({"tool": "Bash", "input": {"command": format!("perl -e 'sleep 600' {marker}"),
        "description": "a background command", "run_in_background": true}});
    let script = json!([[command], text("started"), text("after")]);
    let (f, _api) = boot(cx, script);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    wait_for(cx, START, |cx| {
        running(&marker) && !s.read(cx).tasks.is_empty()
    });
    let task = s.read_with(cx, |s, _| s.tasks[0].id.clone());
    s.read_with(cx, |s, _| s.stop_task(&task));
    wait_for(cx, START, |cx| s.read(cx).tasks.is_empty());
    // On Windows the CLI ends the command's shell alone, so the command runs on until the CLI
    // goes (docs/TECHDEBT.md).
    let windows = cfg!(windows) && wsl().is_none();
    if !windows {
        wait_for(cx, START, |_| !running(&marker));
    }
    assert_eq!(state(&s, cx), State::Idle);
    let from = s.read_with(cx, |s, _| s.items.len());
    run(&s, "again", cx);
    assert_eq!(said(&s, from, cx), "after");
    if windows {
        assert!(running(&marker));
        cx.update(|_| drop(s));
        wait_for(cx, Duration::from_secs(30), |_| !running(&marker));
    }
}

#[gpui::test]
#[ignore = "make agent-test"]
fn a_finished_background_command_starts_a_turn_the_session_runs_and_ends(cx: &mut TestAppContext) {
    let command = json!({"tool": "Bash", "input": {"command": "sleep 2",
        "description": "a background command", "run_in_background": true}});
    let (f, _api) = boot(cx, json!([[command], text("started"), text("noticed")]));
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    let ends = |cx: &App| {
        s.read(cx)
            .items
            .iter()
            .filter(|i| matches!(i, Item::End { .. }))
            .count()
    };
    assert_eq!(cx.read(ends), 1);
    wait_for(cx, START, |cx| {
        ends(cx) == 2 && s.read(cx).state == State::Idle
    });
    assert_eq!(said(&s, 0, cx), "startednoticed");
}

#[gpui::test]
#[ignore = "make agent-test"]
fn stop_cancels_a_turn_the_cli_started_itself(cx: &mut TestAppContext) {
    let marker = format!("detached-mark-{}-selfturn", std::process::id());
    let background = json!({"tool": "Bash", "input": {"command": "sleep 2",
        "description": "a background command", "run_in_background": true}});
    let script = json!([
        [background],
        text("started"),
        [bash(&format!("perl -e 'sleep 600' {marker}"))],
        text("stopped")
    ]);
    let (f, _api) = boot(cx, script);
    let s = open(&f, Kind::Chat, cx);
    run(&s, "go", cx);
    wait_for(cx, START, |cx| waiting(&s, cx).is_some());
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Running);
        assert!(s.turn_at().is_some());
    });
    let id = cx.read(|cx| waiting(&s, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    wait_for(cx, START, |_| running(&marker));
    s.update(cx, |s, cx| s.cancel(cx));
    wait_for(cx, START, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        let Some(Item::End { stop, .. }) = s.items.last() else {
            panic!("{:?}", s.items);
        };
        assert_eq!(*stop, Some(StopReason::Cancelled));
    });
    wait_for(cx, Duration::from_secs(30), |_| !running(&marker));
}

/// The host is this test re-run with `HOST` set, SIGKILLed mid-command; on Windows its job closes.
#[gpui::test]
#[ignore = "make agent-test"]
fn a_killed_host_leaves_no_process(cx: &mut TestAppContext) {
    const HOST: &str = "DETACHED_TEST_HOST";
    if std::env::var_os(HOST).is_some() {
        let (_f, _api, marker, s) = mid_command("killed", cx);
        let id = s.read_with(cx, |s, _| s.id.clone()).unwrap();
        println!("host {marker} {id}");
        loop {
            std::thread::park();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let mut host = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "session::tests::real::a_killed_host_leaves_no_process",
        ])
        .args(["--ignored", "--nocapture"])
        .env(HOST, "1")
        .envs(["TMPDIR", "TMP", "TEMP"].map(|k| (k, tmp.path())))
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(host.stdout.take().unwrap()).lines();
    let line = lines.map_while(std::io::Result::ok);
    let mut line = line.filter_map(|l| Some(l.strip_prefix("host ")?.to_string()));
    let line = line.next().expect("the host's session ran its command");
    let (marker, id) = line.split_once(' ').unwrap();
    host.kill().unwrap();
    host.wait().unwrap();
    wait_on(
        cx,
        Duration::from_secs(30),
        |_| (commands(marker), commands(id)),
        |(marked, session)| marked.is_empty() && session.is_empty(),
    );
}
