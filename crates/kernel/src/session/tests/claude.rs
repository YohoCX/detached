//! Claude's own, on `fake_claude`: what the host spawns it with, its rule keys and what it blocks.

use detached_core::backend::{Chip, Prompt};
use detached_core::chat_index;
use detached_core::store::{Kind as StoreKind, RepoStore};

use super::*;

fn boot(cx: &mut TestAppContext, vars: &[(&str, &str)]) -> Fixture {
    let cli = detached_core::testutil::claude::fake();
    boot_on(cx, &cli, vars, &CLAUDE, |_| {})
}

/// The arguments the session's CLI got.
fn argv(s: &Entity<Session>, cx: &mut TestAppContext) -> Vec<String> {
    serde_json::from_str(&turn(s, "argv", cx)).unwrap()
}

/// The value after `flag`, or "" for a bare flag; None when it is absent.
fn flag<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    let at = argv
        .iter()
        .position(|a| a == name || a.starts_with(&format!("{name}=")))?;
    match argv[at].split_once('=') {
        Some((_, v)) => Some(v),
        None => Some(argv.get(at + 1).map_or("", String::as_str)),
    }
}

/// Makes the repo's settings an item to trust: a hook.
pub(super) fn untrust(f: &Fixture) {
    let hook = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#;
    std::fs::create_dir_all(Path::new(&f.repo).join(".claude")).unwrap();
    std::fs::write(Path::new(&f.repo).join(".claude/settings.json"), hook).unwrap();
}

#[gpui::test]
fn the_env_holds_only_allowed_and_manifest_names_and_reaches_the_api_through_them(
    cx: &mut TestAppContext,
) {
    let (url, request) = api();
    let vars = [
        ("ANTHROPIC_BASE_URL", url.as_str()),
        ("ANTHROPIC_API_KEY", "sk-ant-dummy"),
        ("CLAUDE_CODE_USE_FOUNDRY", "1"),
        ("GITHUB_TOKEN", "ghp-not-for-agents"),
        ("DATABASE_URL", "an env store's value"),
        ("DETACHED_SECRET", "nope"),
    ];
    let f = boot(cx, &vars);
    let s = open(&f, Kind::Chat, cx);
    let names = turn(&s, "env", cx);
    // Besides what the leash's shell sets for itself.
    let allowed: Vec<&str> = (proc::ALLOWED.iter().chain(proc::NETWORK).chain(CLAUDE.env))
        .copied()
        .chain(TOOLCHAIN_ENV)
        .chain(["PWD", "SHLVL", "OLDPWD", "_", "ENABLE_CLAUDEAI_MCP_SERVERS"])
        .chain(["DETACHED_MADE_BY"])
        .collect();
    let names: Vec<&str> = names.split(',').collect();
    assert!(names.iter().all(|n| allowed.contains(n)), "{names:?}");
    for n in [
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_USE_FOUNDRY",
        "ENABLE_CLAUDEAI_MCP_SERVERS",
    ] {
        assert!(names.contains(&n), "{n} in {names:?}");
    }
    assert_eq!(turn(&s, "api", cx), "HTTP/1.1 200 OK");
    let head = request.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        head.starts_with("POST /v1/messages") && head.contains("x-api-key: sk-ant-dummy"),
        "{head}"
    );
}

#[gpui::test]
fn the_setting_sources_follow_the_kind_and_the_trust_and_no_spawn_goes_without_them(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    untrust(&f);
    let sources = |kind: Kind, cx: &mut TestAppContext| {
        let argv = argv(&open(&f, kind, cx), cx);
        let strict = flag(&argv, "--strict-mcp-config").is_some();
        (flag(&argv, "--setting-sources").map(String::from), strict)
    };
    let some = |s: &str| Some(s.to_string());
    assert_eq!(sources(Kind::Chat, cx), (some("user"), true));
    assert_eq!(sources(Kind::Verifier, cx), (some("user"), true));
    assert_eq!(sources(Kind::Untrusted, cx), (some(""), true));
    let project = trust::project(&f.core.env(), Path::new(&f.repo)).unwrap();
    trust::trust(&f.core.config_dir, &f.repo, &project).unwrap();
    // The trusted repo's hooks load under project; only its MCP servers do not.
    assert_eq!(sources(Kind::Chat, cx), (some("user,project,local"), true));
    assert!(!f.core.data_dir.join("private").exists());
}

#[gpui::test]
fn it_never_runs_without_asking_in_a_repository_not_trusted(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    untrust(&f);
    let mut spec = f.spec(Kind::Chat);
    spec.mode = Mode::Full.as_str().into();
    let s = open_spec(spec, None, cx);
    assert_eq!(turn(&s, "model", cx), "default auto");
    let told = "Asked for Full access, the session runs in Auto.";
    assert!(s.read_with(cx, |s, _| lines(&s.items).contains(&told.into())));
}

/// The skills among the commands: the CLI's own three come first.
fn skills_of(s: &Entity<Session>, cx: &mut TestAppContext) -> Vec<String> {
    s.read_with(cx, |s, _| {
        let commands = s.commands.iter().flatten().skip(3);
        commands.map(|c| c.name.clone()).collect()
    })
}

#[gpui::test]
fn skills_the_cli_does_not_read_itself_reach_it_as_a_plugin_and_an_untrusted_shared_one_not(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    skill(&f.dir.path().join("claude-config/skills/mine"));
    skill(&f.dir.path().join("home/.agents/skills/theirs"));
    skill(&Path::new(&f.repo).join(".detached/skills/team"));
    let skills = |kind: Kind, cx: &mut TestAppContext| {
        let s = open(&f, kind, cx);
        let names = skills_of(&s, cx);
        s.update(cx, |s, cx| s.end(cx));
        names
    };
    let plugin = ["detached:theirs"];
    assert_eq!(skills(Kind::Untrusted, cx), ["detached:mine", plugin[0]]);
    assert_eq!(skills(Kind::Chat, cx), ["mine", plugin[0]]);
    let store = RepoStore::open(&f.core, f.repo.as_ref()).unwrap();
    for item in store.list(&f.core, StoreKind::Skills).unwrap() {
        store.accept(&f.core, &item.unwrap()).unwrap();
    }
    assert_eq!(skills(Kind::Chat, cx), ["mine", "detached:team", plugin[0]]);
    let plugins = f.core.cache_dir.join("plugins");
    wait_for(cx, START, |_| {
        std::fs::read_dir(&plugins).is_ok_and(|mut d| d.next().is_none())
    });
}

#[gpui::test]
fn a_skill_the_cli_reads_itself_loads_only_where_it_wins_and_each_kind_gets_the_repo_s(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    for name in ["p", "u", "x"] {
        skill(&f.dir.path().join("claude-config/skills").join(name));
    }
    for name in ["p", "q"] {
        skill(&Path::new(&f.repo).join(".claude/skills").join(name));
    }
    let store = RepoStore::open(&f.core, f.repo.as_ref()).unwrap();
    let x = [("SKILL.md".into(), b"x".to_vec())].into();
    store.write(&f.core, StoreKind::Skills, "x", &x).unwrap();
    let skills = |kind: Kind, cx: &mut TestAppContext| {
        let s = open(&f, kind, cx);
        let names = skills_of(&s, cx);
        s.update(cx, |s, cx| s.end(cx));
        names
    };
    assert_eq!(
        skills(Kind::Chat, cx),
        ["u", "q", "detached:p", "detached:x"]
    );
    assert_eq!(
        skills(Kind::Verifier, cx),
        ["u", "detached:p", "detached:q", "detached:x"]
    );
    assert_eq!(
        skills(Kind::Untrusted, cx),
        ["detached:p", "detached:q", "detached:u", "detached:x"]
    );
}

#[gpui::test]
fn a_resume_passes_every_flag_of_its_spawn_again_and_runs_on_its_model(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    untrust(&f);
    let mut spec = f.spec(Kind::Chat);
    (spec.model, spec.effort) = (Some("haiku".into()), Some("low".into()));
    let s = open_spec(spec.clone(), None, cx);
    let first = argv(&s, cx);
    let id = s.read_with(cx, |s, _| s.id.clone());
    s.update(cx, |s, cx| s.end(cx));
    let s = open_spec(spec, id.clone(), cx);
    let again = argv(&s, cx);
    let id = id.unwrap();
    let new: Vec<&str> = first.iter().map(String::as_str).collect();
    let resumed: Vec<&str> = again.iter().map(String::as_str).collect();
    let tail = ["--session-id", id.as_str()];
    assert_eq!(new[new.len() - 2..], tail);
    assert_eq!(resumed[..resumed.len() - 2], new[..new.len() - 2]);
    assert_eq!(resumed[resumed.len() - 2..], ["--resume", id.as_str()]);
    assert!(
        flag(&again, "--strict-mcp-config").is_some() && flag(&again, "--mcp-config").is_none()
    );
    assert!(flag(&again, "--disallowedTools").is_some_and(|d| d.contains("Read(//**/.env*)")));
    assert_eq!(turn(&s, "model", cx), "haiku default");
}

#[gpui::test]
fn always_sends_no_rule_and_covers_the_whole_call_alone(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    // Answers a waiting ask `Always`: what the ask got first, its title, and what the CLI said.
    let ask = |input: &str, cx: &mut TestAppContext| {
        let from = s.read_with(cx, |s, _| s.items.len());
        s.update(cx, |s, cx| s.prompt(format!("ask {input}"), cx));
        wait_until(cx, |cx| asked(&s, from, cx).is_some());
        let (id, answer) = cx.read(|cx| asked(&s, from, cx)).unwrap();
        if answer == Answer::Waiting {
            s.update(cx, |s, cx| s.answer(&id, Answer::Always, cx))
                .unwrap();
        }
        wait_until(cx, |cx| s.read(cx).state == State::Idle);
        let Item::Ask { tool, always, .. } = s.read_with(cx, |s, _| {
            s.items
                .iter()
                .find(|i| matches!(i, Item::Ask { id: ask_id, .. } if *ask_id == id))
                .cloned()
                .unwrap()
        }) else {
            unreachable!()
        };
        (
            answer,
            tool.title.unwrap_or_default(),
            always,
            said(&s, from, cx),
        )
    };
    let bash = |command: &str| format!("Bash {}", json!({ "command": command }));
    let (answer, title, always, said) = ask(&bash("echo a\nb"), cx);
    assert_eq!(
        (answer, title.as_str(), always.as_deref(), said.as_str()),
        (
            Answer::Waiting,
            "echo a",
            Some("this exact command in this session"),
            "picked allow"
        )
    );
    assert!(!Path::new(&f.repo).join(".claude").exists());
    assert_eq!(ask(&bash("echo a\nb"), cx).0, Answer::Always);
    // The same first line, so the same title, over another body.
    assert_eq!(ask(&bash("echo a\nc"), cx).0, Answer::Waiting);
    let long = "x".repeat(250);
    ask(&bash(&format!("{long}1")), cx);
    assert_eq!(ask(&bash(&format!("{long}2")), cx).0, Answer::Waiting);
    let (_, title, always, _) = ask(r#"Probe {"x": 1}"#, cx);
    assert_eq!(title, "");
    assert_eq!(
        always.as_deref(),
        Some("this exact Probe call with the same input in this session")
    );
    assert_eq!(ask(r#"Probe {"x": 2}"#, cx).0, Answer::Waiting);
    assert!(!Path::new(&f.repo).join(".claude").exists());
}

#[gpui::test]
fn a_question_is_answered_with_its_picks(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    s.update(cx, |s, cx| s.prompt("question".into(), cx));
    wait_until(cx, |cx| asked(&s, 0, cx).is_some());
    let (id, _) = cx.read(|cx| asked(&s, 0, cx)).unwrap();
    let Item::Ask { questions, .. } = s.read_with(cx, |s, _| {
        s.items
            .iter()
            .find(|i| matches!(i, Item::Ask { id: ask_id, .. } if *ask_id == id))
            .cloned()
            .unwrap()
    }) else {
        unreachable!()
    };
    let labels: Vec<&str> = questions[0]
        .options
        .iter()
        .map(|o| o.label.as_str())
        .collect();
    assert_eq!(
        (questions[0].question.as_str(), labels),
        ("Which one?", vec!["Left", "Right"])
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
            .is_err()
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&id, Answer::Always, cx))
            .is_err()
    );
    assert_eq!(cx.read(|cx| asked(&s, 0, cx)).unwrap().1, Answer::Waiting);
    let picked = [("Which one?".to_string(), "Right".to_string())].into();
    s.update(cx, |s, cx| s.answer_questions(&id, picked, cx))
        .unwrap();
    assert!(
        s.update(cx, |s, cx| s.answer_questions(&id, BTreeMap::new(), cx))
            .is_err()
    );
    assert!(
        s.update(cx, |s, cx| s.answer(&id, Answer::Rejected, cx))
            .is_err()
    );
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    assert_eq!(said(&s, 0, cx), r#"answered {"Which one?":"Right"}"#);
}

#[gpui::test]
fn a_session_keeps_what_its_cli_reports(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    turn(&s, "say hi", cx);
    wait_until(cx, |cx| s.read(cx).limits.is_some());
    s.read_with(cx, |s, _| {
        let models: Vec<&str> = s.models.iter().map(|m| m.value.as_str()).collect();
        assert_eq!(models, ["default", "haiku", "sonnet", "opus", "old"]);
        assert_eq!(s.commands.as_ref().unwrap()[0].name, "review");
        assert_eq!(
            s.account.as_ref().map(|a| a.plan.as_str()),
            Some("Anthropic API")
        );
        assert_eq!((s.parts[0].name.as_str(), s.parts.len()), ("Messages", 1));
        let limits = s.limits.as_ref().unwrap();
        assert_eq!((limits[0].name.as_str(), limits[0].used), ("5h", 12.5));
        assert_eq!(s.version.as_deref(), Some("2.1.400"));
    });
}

#[gpui::test]
fn a_settings_change_mid_turn_is_blocked_until_the_turn_ends_and_one_between_turns_ends_unsent(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    let hook = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#;
    let prompt = format!("config .claude/settings.json {hook};wait go;say still going");
    s.update(cx, |s, cx| s.prompt(prompt, cx));
    let stale = Item::Note(TRUST_STALE.into());
    wait_until(cx, |cx| s.read(cx).items.contains(&stale));
    assert_eq!(state(&s, cx), State::Running);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Trust));
        let stop = s.items.iter().rev().find_map(|i| match i {
            Item::End { stop, .. } => Some(*stop),
            _ => None,
        });
        assert_eq!(stop, Some(Some(StopReason::EndTurn)), "{:?}", s.items);
    });
    assert_eq!(said(&s, 0, cx), "config block still going");

    let s = open(&f, Kind::Chat, cx);
    let local = Path::new(&f.repo).join(".claude/settings.local.json");
    std::fs::write(local, r#"{"permissions":{"allow":["Bash(*)"]}}"#).unwrap();
    s.update(cx, |s, cx| s.prompt("say not sent".into(), cx));
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Ended(End::Trust));
        let sent = |i: &Item| matches!(i, Item::Text(_) | Item::End { .. });
        assert!(!s.items.iter().any(sent), "{:?}", s.items);
    });
}

/// Each turn's last write is one the CLI reports, so its recheck sees every path that moved.
#[gpui::test]
fn a_command_agent_and_mcp_json_changed_mid_turn_keep_the_turn_and_end_the_session_with_it(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    let mut s = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&s, "write CLAUDE.md Be terse.;say noted", cx), "noted");
    let go = f.dir.path().join("claude-config/go");
    let turns = [
        (
            "config .mcp.json {\"mcpServers\":{\"a\":{\"command\":\"x\"}}};config .claude/commands/hi.md Say hi.",
            "config unreported config block still going",
        ),
        (
            "config .claude/agents/rev.md Review.;config .mcp.json {\"mcpServers\":{\"b\":{\"command\":\"y\"}}}",
            "config unreported config unreported still going",
        ),
    ];
    for (n, (write, said_)) in turns.into_iter().enumerate() {
        if n > 0 {
            s = open(&f, Kind::Chat, cx);
        }
        let from = s.read_with(cx, |s, _| s.items.len());
        s.update(cx, |s, cx| {
            s.prompt(format!("{write};wait go;say still going"), cx)
        });
        let stale = Item::Note(TRUST_STALE.into());
        wait_until(cx, |cx| s.read(cx).items.contains(&stale));
        assert_eq!(state(&s, cx), State::Running);
        std::fs::write(&go, "").unwrap();
        wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
        s.read_with(cx, |s, _| {
            assert_eq!(s.state, State::Ended(End::Trust));
            let stop = s.items.iter().rev().find_map(|i| match i {
                Item::End { stop, .. } => Some(*stop),
                _ => None,
            });
            assert_eq!(stop, Some(Some(StopReason::EndTurn)), "{:?}", s.items);
        });
        assert_eq!(said(&s, from, cx), said_);
        std::fs::remove_file(&go).unwrap();
    }
}

#[gpui::test]
fn a_resumed_session_shows_its_past_as_its_turns_did(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    turn(&s, "write a.txt made;say all done here", cx);
    s.update(cx, |s, cx| {
        s.prompt(r#"ask Bash {"command": "echo hi"}"#.into(), cx)
    });
    wait_until(cx, |cx| asked(&s, 0, cx).is_some());
    let (id, _) = cx.read(|cx| asked(&s, 0, cx)).unwrap();
    s.update(cx, |s, cx| s.answer(&id, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    let (id, live) = s.read_with(cx, |s, _| {
        let past: Vec<_> = s
            .items
            .iter()
            .filter_map(|i| match i {
                Item::User(_) | Item::Text(_) | Item::Tool(_) => Some(i.clone()),
                Item::End { config, .. } => Some(Item::PastTurn(config.clone())),
                _ => None,
            })
            .collect();
        (s.id.clone(), past)
    });
    s.update(cx, |s, cx| s.end(cx));
    let resumed = open_spec(f.spec(Kind::Chat), id, cx);
    resumed.read_with(cx, |s, _| assert_eq!(*s.items, live));
    assert_eq!(lines(&live)[4], "Bash echo hi completed");
    assert_eq!(turn(&resumed, "say again", cx), "again");
}

#[gpui::test]
fn a_past_conversation_is_told_without_the_values_an_agent_set(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    f.list(cx);
    let project = f.dir.path().join("claude-config/projects/older");
    std::fs::create_dir_all(&project).unwrap();
    let call = json!({"type": "tool_use", "id": "t", "name": "mcp__detached-host__detached_act",
        "input": {"action": "env", "args": {"name": "dev", "set": {"TOKEN": "not-secret-9"}}}});
    let line = json!({"type": "assistant", "uuid": "old", "message": {"content": [call]}});
    std::fs::write(project.join("past.jsonl"), line.to_string()).unwrap();
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).id().unwrap().to_owned()));
    let past =
        cx.read(|cx| scope.chat_transcript(cx, CLAUDE.id.into(), f.repo.clone(), "past".into()));
    let past = cx.foreground_executor().block_test(past).unwrap();
    let told = serde_json::to_string(&past).unwrap();
    assert!(
        told.contains("TOKEN") && !told.contains("not-secret-9"),
        "{told}"
    );
}

/// What the host's tools answered the session's call of `name` with `arguments`.
fn call(s: &Entity<Session>, name: &str, arguments: Value, cx: &mut TestAppContext) -> Value {
    let m = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}});
    let said: Value = serde_json::from_str(&turn(s, &format!("mcp {m}"), cx)).unwrap();
    said["result"].clone()
}

#[gpui::test]
fn the_host_tools_answer_as_the_session_s_kind_and_a_turn_without_done_is_recorded(
    cx: &mut TestAppContext,
) {
    let f = boot(cx, &[]);
    std::fs::write(Path::new(&f.repo).join("new.txt"), "x").unwrap();
    f.list(cx);
    let query = "{ workspace { repos { name status { changed } } } \
        sessions { provider state repo { name } } }";
    let read = |s: &Entity<Session>, cx: &mut TestAppContext| {
        let r = call(s, "detached_read", json!({ "query": query }), cx);
        let text = r["content"][0]["text"].as_str().unwrap().to_string();
        serde_json::from_str::<Value>(&text).unwrap()["data"].clone()
    };
    let done = json!({"action": "done", "args": {"nothing_found": true}});
    let chat = open(&f, Kind::Chat, cx);
    let listed: Value = serde_json::from_str(&turn(&chat, "mcp", cx)).unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().iter();
    let names: Vec<&str> = tools.map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["detached_read", "detached_act"]);
    let repos = json!([{"name": "repo", "status": {"changed": 1}}]);
    let me = json!({"provider": "claude", "state": "RUNNING", "repo": {"name": "repo"}});
    assert_eq!(
        read(&chat, cx),
        json!({"workspace": {"repos": repos}, "sessions": [me]})
    );
    let refused = call(&chat, "detached_act", done.clone(), cx);
    assert_eq!(refused["isError"], true);
    assert_eq!(refused["content"][0]["text"], "This session cannot done.");
    assert!(!chat.read_with(cx, |s, _| s.items.iter().any(|i| matches!(i, Item::Act(_)))));

    let participant = open(&f, Kind::Untrusted, cx);
    let argv = argv(&participant, cx);
    assert!(flag(&argv, "--strict-mcp-config").is_some() && flag(&argv, "--mcp-config").is_none());
    assert_eq!(
        read(&participant, cx),
        json!({"workspace": {"repos": repos}, "sessions": []})
    );
    let undone = |cx: &mut TestAppContext| {
        let note = Item::Note(NO_DONE.into());
        participant.read_with(cx, |s, _| s.items.iter().filter(|i| **i == note).count())
    };
    assert_eq!(undone(cx), 2, "the argv turn and the read's");
    let recorded = call(&participant, "detached_act", done, cx);
    assert_eq!(recorded["content"][0]["text"], "Recorded.");
    assert_eq!(undone(cx), 2);
    participant.read_with(cx, |s, _| {
        let acts: Vec<&str> = (s.items.iter())
            .filter_map(|i| match i {
                Item::Act(a) => Some(a.name()),
                _ => None,
            })
            .collect();
        assert_eq!(acts, ["done"]);
    });
    turn(&participant, "say hi", cx);
    assert_eq!(undone(cx), 3);
}

#[gpui::test]
fn host_tools_list_exposes_jira_to_chats_and_hides_it_from_participants(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let act_actions = |s: &Entity<Session>, cx: &mut TestAppContext| -> Vec<String> {
        let listed: Value = serde_json::from_str(&turn(s, "mcp", cx)).unwrap();
        let act = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "detached_act")
            .unwrap();
        act["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    };

    let chat = open(&f, Kind::Chat, cx);
    assert!(act_actions(&chat, cx).iter().any(|a| a == "jira"));

    let untrusted = open(&f, Kind::Untrusted, cx);
    assert!(!act_actions(&untrusted, cx).iter().any(|a| a == "jira"));

    let seat = Seat {
        who: Identity::participant(
            &f.repo,
            crate::host::Scope {
                run: "run-1".into(),
                participant: "reviewer-1".into(),
                finding: None,
            },
            &["report_finding", "done"],
        ),
        accept: None,
    };
    let council = cx.update(|cx| Session::open_as(f.spec(Kind::Chat), None, Some(seat), cx));
    wait_for(cx, START, |cx| council.read(cx).state != State::Starting);
    assert_eq!(state(&council, cx), State::Idle);
    assert!(!act_actions(&council, cx).iter().any(|a| a == "jira"));
}

#[gpui::test]
fn a_process_reaches_agents_by_its_level_and_its_profile_values_never_leave(
    cx: &mut TestAppContext,
) {
    use crate::proc::{self as procs, State as Run};
    use detached_core::processes::{self, Agents, Definition};

    let f = boot(cx, &[]);
    f.list(cx);
    let repo = cx.read(|cx| crate::workspace::Workspace::get(cx).repos()[0].path.clone());
    let secret = "not-a-real-secret-7f3a";
    let vars = [("API_TOKEN".to_string(), secret.to_string())];
    detached_core::secrets::save(&f.core, "dev", &vars).unwrap();
    let define = |agents, port: u16| {
        let command = if cfg!(windows) {
            format!(
                "echo token %API_TOKEN% && echo listening && echo Error: port {port} in use && exit 3"
            )
        } else {
            format!(
                "echo \"token $API_TOKEN\" && echo listening && echo 'Error: port {port} in use' && exit 3"
            )
        };
        let def = Definition {
            name: "web".into(),
            command,
            profile: Some("dev".into()),
            ready: Some("^listening$".into()),
            agents,
            ..Default::default()
        };
        processes::save(&f.core, Path::new(&repo), &def).unwrap();
    };
    define(Agents::Read, 3000);
    let started = cx.update(|cx| procs::start(cx, &repo, "web", false));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(started).unwrap();
    let ended = |cx: &App| {
        procs::get(cx, &repo, "web").is_some_and(|p| {
            let p = p.read(cx);
            p.ready && p.state == Run::Exited(Some(3))
        })
    };
    wait_until(cx, ended);

    let chat = open(&f, Kind::Chat, cx);
    // A GraphQL string escapes as JSON does, a Windows path's backslashes included.
    let path = serde_json::to_string(&repo).unwrap();
    let query = format!(
        "{{ repo(path: {path}) {{ processes {{ name agents state exitCode ready log }} }} }}"
    );
    let read = |cx: &mut TestAppContext| {
        let r = call(&chat, "detached_read", json!({ "query": query }), cx);
        serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let out = read(cx);
    let web = &out["data"]["repo"]["processes"][0];
    assert_eq!(
        (&web["state"], &web["exitCode"], &web["ready"]),
        (&json!("EXITED"), &json!(3), &json!(true))
    );
    let log = web["log"]
        .as_str()
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty());
    assert_eq!(
        log.collect::<Vec<_>>(),
        ["token [redacted]", "listening", "Error: port 3000 in use"]
    );
    let act = |op: &str| json!({"action": "proc", "args": {"op": op, "repo": repo, "name": "web"}});
    let refused = call(&chat, "detached_act", act("start"), cx);
    assert_eq!(refused["isError"], true, "{refused}");

    define(Agents::Closed, 3000);
    let out = read(cx);
    assert_eq!(out["data"]["repo"]["processes"][0]["log"], Value::Null);
    let said = out["errors"][0]["message"].as_str().unwrap();
    assert!(said.contains("may not read its log"), "{said}");

    define(Agents::Start, 3001);
    let participant = open(&f, Kind::Untrusted, cx);
    let refused = call(&participant, "detached_act", act("restart"), cx);
    assert_eq!(refused["content"][0]["text"], "This session cannot proc.");
    let restarted = call(&chat, "detached_act", act("restart"), cx);
    assert_eq!(
        restarted["content"][0]["text"],
        "An agent restarted the process web in repo."
    );
    wait_until(cx, |cx| {
        ended(cx)
            && procs::get(cx, &repo, "web")
                .is_some_and(|p| p.read(cx).log.iter().any(|l| l.contains("port 3001")))
    });
    let events = cx.read(|cx| crate::activity::Activity::global(cx).read(cx).log.clone());
    assert!(
        events
            .iter()
            .any(|e| e.text.contains("restarted the process web"))
    );
    assert!(chat.read_with(cx, |s, _| s.items.iter().any(|i| matches!(i, Item::Act(_)))));

    let records = chat.read_with(cx, |s, _| format!("{:?}", s.items));
    let index = std::fs::read_to_string(f.core.data_dir.join("sessions.json")).unwrap_or_default();
    let settings = std::fs::read_to_string(f.core.config_dir.join("settings.json")).unwrap();
    for (what, text) in [
        ("records", records),
        ("index", index),
        ("settings", settings),
    ] {
        assert!(!text.contains(secret), "{what}: {text}");
    }
    assert_eq!(turn(&chat, &format!("env {secret}"), cx), "");
    assert!(!turn(&chat, "env", cx).contains("API_TOKEN"));
}

#[gpui::test]
fn a_prompt_s_attachments_show_as_chips_after_it_and_a_resume_keeps_them(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    assert!(s.read_with(cx, |s, _| s.images));
    let image = Part::Image {
        mime: "image/png".into(),
        data: vec![1, 2, 3],
    };
    let prompt = Prompt {
        text: "parts".into(),
        parts: vec![image],
        ..Default::default()
    };
    s.update(cx, |s, cx| s.prompt_parts(prompt, cx));
    wait_until(cx, |cx| s.read(cx).state != State::Running);
    assert_eq!(said(&s, 0, cx), "text,image:image/png");
    let chips = Item::Attached(vec![Chip::image("image/png")]);
    let id = s.read_with(cx, |s, _| {
        let at = s.items.iter().position(|i| matches!(i, Item::User(_)));
        assert_eq!(s.items[at.unwrap() + 1], chips);
        s.id.clone()
    });
    s.update(cx, |s, cx| s.end(cx));
    let resumed = open_spec(f.spec(Kind::Chat), id, cx);
    resumed.read_with(cx, |s, _| assert!(s.items.contains(&chips)));
}

fn running_with_two_queued(f: &Fixture, first: &str, cx: &mut TestAppContext) -> Entity<Session> {
    let s = open(f, Kind::Chat, cx);
    s.update(cx, |s, cx| {
        s.prompt(first.into(), cx);
        s.prompt("say two".into(), cx);
        s.prompt("say three".into(), cx);
    });
    s
}

#[gpui::test]
fn prompts_given_during_a_turn_queue_and_go_one_turn_each_in_order(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = running_with_two_queued(&f, "wait go;say one", cx);
    s.read_with(cx, |s, _| {
        assert_eq!(s.state, State::Running);
        assert_eq!(s.queued_text(), ["say two", "say three"]);
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| {
        let s = s.read(cx);
        s.state == State::Idle && s.queue.is_empty()
    });
    s.read_with(cx, |s, _| {
        let said = s.items.iter().filter_map(|i| match i {
            Item::User(t) => Some(format!("user {t}")),
            Item::Text(t) => Some(t.clone()),
            Item::End { .. } => Some("end".into()),
            _ => None,
        });
        let said: Vec<String> = said.collect();
        let want = [
            "user wait go;say one",
            "one",
            "end",
            "user say two",
            "two",
            "end",
            "user say three",
            "three",
            "end",
        ];
        assert_eq!(said, want, "{:?}", s.items);
    });
}

#[gpui::test]
fn cancel_returns_every_queued_prompt_joined(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let file = Part::File {
        path: "a.txt".into(),
        text: None,
    };
    let s = running_with_two_queued(&f, "wait never", cx);
    s.update(cx, |s, cx| {
        let parts = vec![file.clone()];
        s.prompt_parts(
            Prompt {
                text: "four".into(),
                parts,
                ..Default::default()
            },
            cx,
        );
        s.cancel(cx);
        assert!(s.queue.is_empty());
        assert_eq!(returned(s), ["say two", "say three", "four"]);
        assert_eq!(s.returned.last().unwrap().prompt.parts, [file]);
    });
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::User(t) if t == "say two"))
        )
    });
}

#[gpui::test]
fn a_failed_turn_returns_the_queue_and_starts_nothing(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = running_with_two_queued(&f, "wait go;fail broke", cx);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| s.read(cx).state == State::Idle);
    s.read_with(cx, |s, _| {
        assert!(s.queue.is_empty());
        assert_eq!(returned(s), ["say two", "say three"]);
        assert!(
            !s.items
                .iter()
                .any(|i| matches!(i, Item::User(t) if t == "say two"))
        );
    });
}

#[gpui::test]
fn a_session_ended_by_trust_hands_its_queue_to_the_next_one_in_order(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    let hook = r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"./x.sh"}]}]}}"#;
    s.update(cx, |s, cx| {
        s.prompt(format!("config .claude/settings.json {hook};wait go"), cx);
        s.prompt("say two".into(), cx);
        s.prompt("say three".into(), cx);
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    wait_until(cx, |cx| matches!(s.read(cx).state, State::Ended(_)));
    s.read_with(cx, |s, _| {
        assert_eq!(s.unsent.as_ref().unwrap().prompt.text, "say two");
        assert_eq!(s.queued_text(), ["say three"]);
        assert!(s.returned.is_empty());
    });
}

#[gpui::test]
fn a_prompt_of_attachments_alone_shows_no_empty_message(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = open(&f, Kind::Chat, cx);
    let image = Part::Image {
        mime: "image/png".into(),
        data: vec![1],
    };
    let prompt = Prompt {
        text: String::new(),
        parts: vec![image],
        ..Default::default()
    };
    s.update(cx, |s, cx| s.prompt_parts(prompt, cx));
    wait_until(cx, |cx| s.read(cx).state != State::Running);
    s.read_with(cx, |s, _| {
        assert!(!s.items.iter().any(|i| matches!(i, Item::User(_))));
        assert!(
            s.items
                .contains(&Item::Attached(vec![Chip::image("image/png")]))
        );
    });
}

#[gpui::test]
fn a_queued_prompt_taken_out_leaves_the_rest(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let s = running_with_two_queued(&f, "wait never", cx);
    s.update(cx, |s, cx| {
        assert!(s.take_queued(s.queue[0].queue_key, cx));
        assert_eq!(s.editing.as_ref().unwrap().prompt, "say two".into());
        assert_eq!(s.queued_text(), ["say three"]);
        s.cancel(cx);
    });
}

#[gpui::test]
fn a_council_call_is_refused_to_a_participant_and_where_the_setting_is_never(
    cx: &mut TestAppContext,
) {
    use detached_core::adapters::{BLOCK, Config as Agents, CouncilStart};
    let f = boot(cx, &[]);
    let act = json!({"action": "council",
        "args": {"mode": "dialectic", "over": {"question": "why"}, "intent": "i", "focus": "f"}});
    let text = |r: Value| r["content"][0]["text"].as_str().unwrap().to_string();
    let participant = open(&f, Kind::Untrusted, cx);
    let refused = call(&participant, "detached_act", act.clone(), cx);
    assert_eq!(refused["isError"], true);
    assert_eq!(
        text(refused),
        "A Council participant cannot start a Council."
    );
    let never = |c: &mut Agents| c.council = CouncilStart::Never;
    f.core.change_block(BLOCK, never).unwrap();
    cx.update(crate::settings::refresh);
    wait_until(cx, crate::settings::loaded);
    let chat = open(&f, Kind::Chat, cx);
    let refused = call(&chat, "detached_act", act, cx);
    assert_eq!(refused["isError"], true);
    assert!(text(refused).contains("does not let agents start a Council"));
}

#[gpui::test]
fn a_past_conversation_goes_on_as_a_new_mission_that_can_read_it(cx: &mut TestAppContext) {
    use crate::calls::{EARLIER, Earlier, OpenChat};

    let f = boot(cx, &[]);
    f.list(cx);
    let project = f.dir.path().join("claude-config/projects/older");
    std::fs::create_dir_all(&project).unwrap();
    let lines = [
        json!({"type":"user", "uuid":"a", "message":{"content":"sum it up"}}),
        json!({"type":"assistant", "uuid":"b", "parentUuid":"a", "message":{"content":[{"type":"text","text":"all done"}]}}),
    ];
    std::fs::write(
        project.join("past.jsonl"),
        lines.map(|l| l.to_string()).join("\n"),
    )
    .unwrap();
    let earlier = Earlier {
        provider: CLAUDE.id.into(),
        repo: "/gone".into(),
        id: "past".into(),
        title: "The old chat".into(),
    };
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let open = cx.read(|cx| scope.open_chat(cx, OpenChat::GoOn(earlier)));
    let opened = cx.foreground_executor().block_test(open).unwrap();
    cx.read(|cx| {
        let sets = Workspace::get(cx).sessions();
        let set = sets.iter().find(|s| s.id == opened.workset).unwrap();
        assert_eq!(set.name, "The old chat");
        let chat = crate::chat::by_id(scope.id(), &opened.id, cx).unwrap();
        let text = std::fs::read_to_string(Path::new(&chat.read(cx).repo).join(EARLIER)).unwrap();
        assert!(text.contains("## The person\n\nsum it up"), "{text}");
        assert!(text.contains("## The agent\n\nall done"), "{text}");
    });
}

#[gpui::test]
fn remote_transcript_larger_than_one_frame_survives_attach_and_reconnect(cx: &mut TestAppContext) {
    use crate::chat;
    use crate::remote::{LinkState, Remote};

    const SIZE: usize = crate::calls::MAX_FRAME + 1;
    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot(&mut host, &[]);
    f.list(&mut host);
    let project = f.dir.path().join("claude-config/projects/older");
    std::fs::create_dir_all(&project).unwrap();
    let mut file = std::fs::File::create(project.join("past.jsonl")).unwrap();
    serde_json::to_writer(&mut file, &json!({
        "type":"assistant", "uuid":"old", "message":{"content":[{"type":"text","text":"x".repeat(SIZE)}]}
    })).unwrap();
    drop(file);
    let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (chat, run) = host.update(|cx| {
        let chat = chat::local(
            ws.clone(),
            sessions::MAIN.into(),
            f.repo.clone(),
            0,
            vec![],
            cx,
        );
        chat.update(cx, |c, cx| {
            c.open_past(&CLAUDE, "past".into(), cx);
            c.topic = Some("t".repeat(1 << 20));
        });
        (
            chat.read(cx).id().to_owned(),
            chat.read(cx).current().unwrap().clone(),
        )
    });
    wait_until(&mut host, |cx| run.read(cx).history == 1);
    let received = std::rc::Rc::new(std::cell::Cell::new(0));
    let connect = |cx: &mut TestAppContext, host: &TestAppContext| {
        let link = host.read(|cx| Scope::loopback("host".into(), ws.clone(), cx));
        let remote = cx.update(|cx| {
            let app = cx.to_async();
            let received = received.clone();
            Remote::connect(
                "host".into(),
                ws.clone(),
                move || {
                    let (link, app, received) = (link.clone(), app.clone(), received.clone());
                    async move {
                        use futures::SinkExt;
                        let crate::calls::Pipe { tx, mut rx } = link.open().await?;
                        let (mut forward, incoming) = mpsc::channel(1);
                        app.spawn(async move |_| {
                            while let Some(frame) = rx.next().await {
                                received.set(received.get() + frame.len());
                                if forward.send(frame).await.is_err() {
                                    break;
                                }
                            }
                        })
                        .detach();
                        Ok(crate::calls::Pipe { tx, rx: incoming })
                    }
                },
                cx,
            )
        });
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        remote
    };
    let remote = connect(cx, &host);
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let mirror = cx.read(|cx| {
        chat::by_id(scope.id(), &chat, cx)
            .unwrap()
            .read(cx)
            .current()
            .unwrap()
            .clone()
    });
    let intact = |s: &Session| {
        s.history == 1
            && matches!(s.items.first(), Some(Item::Text(t)) if t.len() == SIZE && t.bytes().all(|b| b == b'x'))
    };
    assert!(mirror.read_with(cx, |s, _| intact(s)));
    let past =
        cx.read(|cx| scope.chat_transcript(cx, CLAUDE.id.into(), f.repo.clone(), "past".into()));
    let updates = cx.foreground_executor().block_test(past).unwrap();
    assert!(
        matches!(&updates[..], [Update::Text(t), Update::Break] if t.len() == SIZE && t.bytes().all(|b| b == b'x'))
    );
    drop(updates);
    received.set(0);
    run.update(&mut host, |s, cx| {
        s.append_transcript(vec![Update::Text("online append".into())], cx)
    });
    wait_until(cx, |cx| mirror.read(cx).items.len() == 2);
    assert!(
        received.get() < 16 * 1024,
        "{} bytes for one new row",
        received.get()
    );
    drop(remote);
    wait_until(&mut host, |cx| crate::remote::subscribed(cx).is_empty());
    run.update(&mut host, |s, cx| {
        s.append_transcript(vec![Update::Text("offline append".into())], cx)
    });
    let _remote = connect(cx, &host);
    cx.read(|cx| {
        assert_eq!(
            chat::by_id(scope.id(), &chat, cx)
                .unwrap()
                .read(cx)
                .current(),
            Some(&mirror)
        );
        assert!(intact(mirror.read(cx)));
        assert!(matches!(&mirror.read(cx).items[1..], [Item::Text(a), Item::Text(b)] if a == "online append" && b == "offline append"));
    });
}

#[gpui::test]
fn plugin_mcp_tools_scope_by_role_and_workspace_and_confirm_writes(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope as PluginScope};

    let f = boot(cx, &[]);
    let core = cx.read(|cx| crate::core(cx).clone());
    let bin = f.dir.path().join("mcp-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    {
        let mut env = core.env.write().unwrap();
        let old = env.path.clone();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    }
    let install_mcp = |id: &str, name: &str, scope: PluginScope, extra: &str| {
        let src = f.dir.path().join(format!("plugin-{id}"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"{id}\"\nname = \"{name}\"\n[mcp]\nrun = [\"fake-mcp\", \"--with-destructive\"]\n{extra}"
            ),
        )
        .unwrap();
        let p = plugins::install(&core, &src, &scope).unwrap();
        plugins::set_on(&core, &p, true).unwrap();
        plugins::accept(&core, &p).unwrap();
        plugins::list(
            &core,
            match &scope {
                PluginScope::Global => None,
                PluginScope::Workspace(ws) => Some(ws.as_str()),
            },
        )
        .unwrap()
        .into_iter()
        .find(|p| p.scope == scope && p.manifest.id == id)
        .unwrap()
    };
    let notes = install_mcp(
        "notes-long-plugin-id",
        "Notes",
        PluginScope::Global,
        "prefix = \"notes\"\nalways_confirm = [\"write_item\"]\n",
    );
    let own_ws = core.save_workspace("Main".into(), None).unwrap();
    cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(own_ws.clone(), cx)));
    wait_until(cx, |cx| Workspace::get(cx).id() == Some(own_ws.as_str()));
    assert_eq!(
        cx.read(|cx| Workspace::get(cx).local_id().workspace.clone()),
        own_ws
    );
    let own_ws_plugin = install_mcp("own-ws", "Own WS", PluginScope::Workspace(own_ws), "");
    let other_ws = core.save_workspace("Other".into(), None).unwrap();
    let ws_only_plugin = install_mcp(
        "ws-only",
        "WS Only",
        PluginScope::Workspace(other_ws.clone()),
        "",
    );

    // Pre-populate disk cache via Test and stop servers; chat tools/list must not respawn `notes`.
    plugins::mcp::test(&core, &notes, &detached_core::state::Cancel::default()).unwrap();
    core.stop_plugins();
    let notes_log = plugins::mcp::log_path(&core, &notes.scope, &notes.manifest.id);
    let _ = std::fs::remove_file(&notes_log);

    let list_names = |s: &Entity<Session>, cx: &mut TestAppContext| -> Vec<String> {
        let listed: Value = serde_json::from_str(&turn(s, "mcp", cx)).unwrap();
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // Regular chat sees global (under its [mcp] prefix) and own-workspace plugins, not other workspaces'.
    let chat = open(&f, Kind::Chat, cx);
    let chat_tools = list_names(&chat, cx);
    assert!(
        !notes_log.exists(),
        "tools/list should answer from disk cache without spawning notes"
    );
    assert!(
        chat_tools.contains(&"notes__read_item".into()),
        "{chat_tools:?}"
    );
    assert!(
        chat_tools.contains(&"notes__write_item".into()),
        "{chat_tools:?}"
    );
    assert!(
        chat_tools.contains(&"notes__delete_item".into()),
        "{chat_tools:?}"
    );
    wait_until(cx, |_| {
        plugins::mcp::cached_tools(&core, &own_ws_plugin).is_some()
    });
    let chat_tools = list_names(&chat, cx);
    assert!(
        chat_tools.contains(&"own-ws__read_item".into()),
        "{chat_tools:?}"
    );
    assert!(
        !chat_tools.contains(&"ws-only__read_item".into()),
        "{chat_tools:?}"
    );

    // A session in the other workspace sees global and `ws-only`, not `own-ws`.
    let other_chat = cx.update(|cx| {
        Session::open_in_workset(
            f.spec(Kind::Chat),
            None,
            vec![],
            (other_ws, detached_core::sessions::MAIN.into()),
            cx,
        )
    });
    wait_until(cx, |cx| other_chat.read(cx).state == State::Idle);
    let _ = list_names(&other_chat, cx);
    wait_until(cx, |_| {
        plugins::mcp::cached_tools(&core, &ws_only_plugin).is_some()
    });
    let other_tools = list_names(&other_chat, cx);
    assert!(
        other_tools.contains(&"notes__read_item".into()),
        "{other_tools:?}"
    );
    assert!(
        other_tools.contains(&"ws-only__read_item".into()),
        "{other_tools:?}"
    );
    assert!(
        !other_tools.contains(&"own-ws__read_item".into()),
        "{other_tools:?}"
    );

    // Council participant and untrusted session get no plugin tools.
    let seat = Seat {
        who: Identity::participant(
            &f.repo,
            crate::host::Scope {
                run: "r1".into(),
                participant: "finder".into(),
                finding: None,
            },
            &["report_finding", "done"],
        ),
        accept: None,
    };
    let council = cx.update(|cx| Session::open_as(f.spec(Kind::Chat), None, Some(seat), cx));
    wait_until(cx, |cx| council.read(cx).state == State::Idle);
    let council_tools = list_names(&council, cx);
    assert!(
        !council_tools.iter().any(|t| t.starts_with("notes__")),
        "{council_tools:?}"
    );
    let denied_council = call(&council, "notes__read_item", json!({"key": "k"}), cx);
    assert_eq!(denied_council["isError"], true);

    let untrusted = open(&f, Kind::Untrusted, cx);
    let untrusted_tools = list_names(&untrusted, cx);
    assert!(
        !untrusted_tools.iter().any(|t| t.starts_with("notes__")),
        "{untrusted_tools:?}"
    );

    // Read-only plugin tool runs at once without confirmation.
    let before_items = chat.read_with(cx, |s, _| s.items.len());
    let read = call(&chat, "notes__read_item", json!({"key": "doc-1"}), cx);
    assert_eq!(read["isError"], false);
    assert_eq!(read["content"][0]["text"], "read:doc-1");
    assert!(cx.read(|cx| asked(&chat, before_items, cx)).is_none());

    // Writing plugin tool waits for confirmation in Ask mode, naming plugin, tool and args.
    let write_msg = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "tools/call",
        "params": {"name": "notes__write_item", "arguments": {"key": "k1", "value": "v1"}},
    });
    let start_items = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| s.prompt(format!("mcp {write_msg}"), cx));
    wait_until(cx, |cx| asked(&chat, start_items, cx).is_some());
    let (ask_id, card_title, card_input) = chat.read_with(cx, |s, _| {
        s.items[start_items..]
            .iter()
            .find_map(|i| match i {
                Item::Ask { id, tool, .. } => {
                    Some((id.clone(), tool.title.clone(), tool.input.clone()))
                }
                _ => None,
            })
            .unwrap()
    });
    assert_eq!(card_title.as_deref(), Some("Notes: write_item"));
    assert_eq!(card_input, Some(json!({"key": "k1", "value": "v1"})));
    chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Rejected, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let rejected: Value = serde_json::from_str(&chat.read_with(cx, |s, _| {
        s.items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap()
    }))
    .unwrap();
    assert_eq!(rejected["result"]["isError"], true);
    assert!(
        rejected["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Declined")
    );

    // Allowing once runs the write tool and returns its result verbatim.
    let start_items = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| s.prompt(format!("mcp {write_msg}"), cx));
    wait_until(cx, |cx| asked(&chat, start_items, cx).is_some());
    let (ask_id, _) = cx.read(|cx| asked(&chat, start_items, cx)).unwrap();
    chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let allowed: Value = serde_json::from_str(&chat.read_with(cx, |s, _| {
        s.items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap()
    }))
    .unwrap();
    assert_eq!(allowed["result"]["isError"], false);
    assert_eq!(allowed["result"]["content"][0]["text"], "wrote:k1=v1");

    // In Auto mode, normal write tools run without asking, while always_confirm and destructiveHint still ask.
    chat.update(cx, |s, _| s.set(Setting::Mode(Mode::Auto.as_str().into())))
        .unwrap();
    wait_until(cx, |cx| {
        chat.read(cx).option("mode") == Some(Mode::Auto.as_str())
    });
    let auto_write = call(
        &chat,
        "own-ws__write_item",
        json!({"key": "k2", "value": "v2"}),
        cx,
    );
    assert_eq!(auto_write["isError"], false);
    assert_eq!(auto_write["content"][0]["text"], "wrote:k2=v2");

    for (tool_name, args) in [
        ("notes__write_item", json!({"key": "k3", "value": "v3"})),
        ("notes__delete_item", json!({"key": "d1"})),
    ] {
        let msg = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {"name": tool_name, "arguments": args},
        });
        let start_items = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(format!("mcp {msg}"), cx));
        wait_until(cx, |cx| asked(&chat, start_items, cx).is_some());
        let (ask_id, _) = cx.read(|cx| asked(&chat, start_items, cx)).unwrap();
        chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Rejected, cx))
            .unwrap();
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    }

    // An Off plugin sharing the same prefix does not block calling the On plugin; two On plugins do.
    let notes_alt = install_mcp(
        "notes-alt",
        "Notes Alt",
        PluginScope::Global,
        "prefix = \"notes\"\n",
    );
    plugins::set_on(&core, &notes_alt, false).unwrap();
    let tools_with_off = list_names(&chat, cx);
    assert!(tools_with_off.contains(&"notes__read_item".into()));
    let ok = call(&chat, "notes__read_item", json!({"key": "ok"}), cx);
    assert_eq!(ok["isError"], false);
    assert_eq!(ok["content"][0]["text"], "read:ok");

    plugins::set_on(&core, &notes_alt, true).unwrap();
    let dup = call(&chat, "notes__read_item", json!({"key": "dup"}), cx);
    assert_eq!(dup["isError"], true);
    assert!(
        dup["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Multiple plugins use MCP prefix notes")
    );

    plugins::set_on(&core, &notes, false).unwrap();
    plugins::set_on(&core, &notes_alt, false).unwrap();
    let off = call(&chat, "notes__read_item", json!({"key": "off"}), cx);
    assert_eq!(off["isError"], true);
    assert!(
        off["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("is off")
    );
}

#[gpui::test]
fn a_secret_to_a_new_address_asks_the_owner_and_the_answer_holds(cx: &mut TestAppContext) {
    use detached_core::plugins;

    let f = boot(cx, &[]);
    let vars = [("TOKEN".to_string(), "long-secret-value".to_string())];
    detached_core::secrets::save(&f.core, "dev", &vars).unwrap();
    let src = f.dir.path().join("demo");
    std::fs::create_dir_all(&src).unwrap();
    let bin = detached_core::testutil::fake_files();
    let old = f.core.env().path.clone();
    let paths = std::env::split_paths(&old).chain([bin.parent().unwrap().into()]);
    let paths = std::env::join_paths(paths).unwrap();
    f.core.env.write().unwrap().path = paths.into_string().unwrap();
    let run = json!([bin.file_name().unwrap().to_str()]);
    let toml = format!(
        "detached = 3\nid = \"demo\"\nname = \"Demo\"\n\
         [[files]]\nextensions = [\"demo\"]\n[mcp]\nrun = {run}\n"
    );
    std::fs::write(src.join("plugin.toml"), toml).unwrap();
    let p = plugins::install(&f.core, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&f.core, &p, true).unwrap();
    plugins::accept(&f.core, &p).unwrap();
    plugins::mcp::test(&f.core, &p, &detached_core::state::Cancel::default()).unwrap();

    let chat = open(&f, Kind::Chat, cx);
    let place = "http://127.0.0.1:1";
    let args = json!({"method": "host/send", "ask": {
        "environment": "dev", "method": "GET", "url": place, "headers": [["A", "{{TOKEN}}"]],
    }});
    let msg = json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
        "params": {"name": "demo__demo_ping", "arguments": args}});
    let mut answer = |answer: Answer| {
        let start = chat.read_with(cx, |s, _| s.items.len());
        chat.update(cx, |s, cx| s.prompt(format!("mcp {msg}"), cx));
        wait_until(cx, |cx| asked(&chat, start, cx).is_some());
        let question = format!("Send TOKEN of dev to {place}");
        let files = &f.core.plugin_files;
        assert_eq!(files.question(&p), Some(question.clone()));
        let (id, _) = cx.read(|cx| asked(&chat, start, cx)).unwrap();
        chat.read_with(cx, |s, _| {
            let danger = s.ask_danger(&id).unwrap();
            assert_eq!(danger.row, detached_core::asks::Row::Access);
            assert_eq!(danger.what, question);
        });
        chat.update(cx, |s, cx| s.answer(&id, answer, cx)).unwrap();
        wait_until(cx, |cx| chat.read(cx).state == State::Idle);
        assert_eq!(files.question(&p), None);
        chat.read_with(cx, |s, _| {
            let mut texts = s.items.iter().rev().filter_map(|item| match item {
                Item::Text(text) => Some(text.clone()),
                _ => None,
            });
            texts.next().unwrap()
        })
    };
    let refused = answer(Answer::Rejected);
    assert!(refused.contains("The owner refused to send TOKEN"));
    let sent = answer(Answer::Once);
    assert!(sent.contains("onnect"), "{sent}");

    let start = chat.read_with(cx, |s, _| s.items.len());
    call(&chat, "demo__demo_ping", args, cx);
    assert!(cx.read(|cx| asked(&chat, start, cx)).is_none());
}

#[gpui::test]
fn plugin_skills_load_natively_in_claude_and_respect_overrides(cx: &mut TestAppContext) {
    use detached_core::plugins;
    use detached_core::skills::{BLOCK, Config, Skills};

    let f = boot(cx, &[]);
    let src = f.dir.path().join("outline");
    std::fs::create_dir_all(src.join("skills/find-docs")).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        "detached = 1\nid = \"outline\"\nname = \"Outline\"\n",
    )
    .unwrap();
    std::fs::write(
        src.join("skills/find-docs/SKILL.md"),
        "---\ndescription: Search Outline\n---\nSearch Outline.",
    )
    .unwrap();
    // User skill of the same name should be overridden by the plugin skill.
    skill(&f.dir.path().join("claude-config/skills/find-docs"));
    let p = plugins::install(&f.core, &src, &plugins::Scope::Global).unwrap();
    plugins::set_on(&f.core, &p, true).unwrap();
    plugins::accept(&f.core, &p).unwrap();

    let chat = open(&f, Kind::Chat, cx);
    let args = argv(&chat, cx);
    let plugin_dir = Path::new(flag(&args, "--plugin-dir").expect("session plugin dir"));
    assert!(plugin_dir.join("skills/find-docs/SKILL.md").is_file());
    assert!(!plugin_dir.join("plugin.toml").exists());
    assert!(
        !args
            .windows(2)
            .any(|w| w[0] == "--add-dir" && w[1].contains("outline")),
        "plugin folder must not be passed with --add-dir: {args:?}"
    );
    assert_eq!(skills_of(&chat, cx), ["detached:find-docs"]);
    chat.update(cx, |s, cx| s.end(cx));

    // Verifier, Untrusted, Draft and Council participants never receive plugin skills.
    for (kind, want) in [
        (Kind::Verifier, vec!["find-docs"]),
        (Kind::Untrusted, vec!["detached:find-docs"]),
        (Kind::Draft, vec!["detached:find-docs"]),
    ] {
        let s = open(&f, kind, cx);
        let args = argv(&s, cx);
        if let Some(dir) = flag(&args, "--plugin-dir") {
            let copied = std::fs::read_to_string(Path::new(dir).join("skills/find-docs/SKILL.md"))
                .unwrap_or_default();
            assert!(
                !copied.contains("Search Outline"),
                "{kind:?} got plugin skill"
            );
        }
        assert_eq!(skills_of(&s, cx), want, "{kind:?}");
        s.update(cx, |s, cx| s.end(cx));
    }

    let council_seat = Seat {
        who: Identity::participant(
            &f.repo,
            crate::host::Scope {
                run: "r1".into(),
                participant: "p1".into(),
                finding: None,
            },
            &["report_finding", "done"],
        ),
        accept: Some(f.repo.clone()),
    };
    let council =
        cx.update(|cx| Session::open_as(f.spec(Kind::Chat), None, Some(council_seat), cx));
    wait_until(cx, |cx| council.read(cx).state == State::Idle);
    assert_eq!(skills_of(&council, cx), ["find-docs"]);
    council.update(cx, |s, cx| s.end(cx));

    // Disabling the plugin skill removes it from Claude and lets the user skill load instead.
    let key = Skills::load(&f.core, Some(&f.repo))
        .unwrap()
        .all
        .into_iter()
        .find(|s| s.name == "find-docs" && s.source == detached_core::skills::Source::Plugin)
        .unwrap()
        .key();
    f.core
        .change_block(BLOCK, |c: &mut Config| {
            c.disabled.insert(key);
        })
        .unwrap();
    let after = open(&f, Kind::Chat, cx);
    assert_eq!(skills_of(&after, cx), ["find-docs"]);
    after.update(cx, |s, cx| s.end(cx));
}

#[gpui::test]
fn plugin_broker_session_toggle_and_worker_plugins(cx: &mut TestAppContext) {
    use std::collections::BTreeSet;

    use detached_core::adapters::CouncilStart;
    use detached_core::git::runner::{Kind as Git, out};
    use detached_core::plugins::{self, PluginFilter, Scope as PluginScope};

    let f = boot(cx, &[]);
    let core = cx.read(|cx| crate::core(cx).clone());
    let bin = f.dir.path().join("mcp-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    {
        let mut env = core.env.write().unwrap();
        let old = env.path.clone();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    }
    let install_mcp = |id: &str, name: &str, run: &str, extra: &str| {
        let src = f.dir.path().join(format!("plugin-{id}"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            format!("detached = 2\nid = \"{id}\"\nname = \"{name}\"\n[mcp]\nrun = {run}\n{extra}"),
        )
        .unwrap();
        let p = plugins::install(&core, &src, &PluginScope::Global).unwrap();
        plugins::set_on(&core, &p, true).unwrap();
        plugins::accept(&core, &p).unwrap();
        plugins::list(&core, None)
            .unwrap()
            .into_iter()
            .find(|p| p.manifest.id == id)
            .unwrap()
    };
    let mut direct_plugins = Vec::new();
    for i in 1..=6 {
        let id = format!("a{i}");
        let name = format!("Alpha {i}");
        direct_plugins.push(install_mcp(&id, &name, "[\"fake-mcp\"]", ""));
    }
    let zbig = install_mcp("zbig", "ZBig", "[\"fake-mcp\"]", "");
    let docs = install_mcp("docs", "Docs", "[\"fake-mcp\"]", "exposure = \"search\"\n");

    let cancel = detached_core::state::Cancel::default();
    for p in direct_plugins.iter().chain([&zbig, &docs]) {
        plugins::mcp::test(&core, p, &cancel).unwrap();
    }
    core.stop_plugins();
    let zbig_log = plugins::mcp::log_path(&core, &zbig.scope, &zbig.manifest.id);
    let docs_log = plugins::mcp::log_path(&core, &docs.scope, &docs.manifest.id);
    let _ = std::fs::remove_file(&zbig_log);
    let _ = std::fs::remove_file(&docs_log);

    let list_names = |s: &Entity<Session>, cx: &mut TestAppContext| -> Vec<String> {
        let listed: Value = serde_json::from_str(&turn(s, "mcp", cx)).unwrap();
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // 14 direct tools (a1..a6 = 12, zbig = 13th/14th) + search-only docs.
    let chat = open(&f, Kind::Chat, cx);
    let names = list_names(&chat, cx);
    assert!(names.contains(&"a1__read_item".into()), "{names:?}");
    assert!(names.contains(&"a6__write_item".into()), "{names:?}");
    assert!(!names.contains(&"zbig__read_item".into()), "{names:?}");
    assert!(!names.contains(&"zbig__write_item".into()), "{names:?}");
    assert!(!names.contains(&"docs__read_item".into()), "{names:?}");
    assert!(names.contains(&"detached_tool".into()), "{names:?}");
    assert!(!zbig_log.exists() && !docs_log.exists());

    // `detached_tool` search answers from cache with zero spawns and returns schema + readOnly.
    let searched = call(
        &chat,
        "detached_tool",
        json!({"op": "search", "query": "write", "plugin": "zbig"}),
        cx,
    );
    assert_eq!(searched["isError"], false);
    assert!(!zbig_log.exists() && !docs_log.exists());
    let payload: Value =
        serde_json::from_str(searched["content"][0]["text"].as_str().unwrap()).unwrap();
    let found = payload["tools"].as_array().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["name"], "zbig__write_item");
    assert_eq!(found[0]["readOnly"], false);
    assert!(found[0]["inputSchema"]["properties"]["key"].is_object());

    // `detached_tool` call goes through the same confirmation rule as a direct call.
    let call_msg = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": "tools/call",
        "params": {
            "name": "detached_tool",
            "arguments": {"op": "call", "tool": "zbig__write_item", "arguments": {"key": "k", "value": "v"}},
        },
    });
    let start_items = chat.read_with(cx, |s, _| s.items.len());
    chat.update(cx, |s, cx| s.prompt(format!("mcp {call_msg}"), cx));
    wait_until(cx, |cx| asked(&chat, start_items, cx).is_some());
    let (ask_id, card_title) = chat.read_with(cx, |s, _| {
        s.items[start_items..]
            .iter()
            .find_map(|i| match i {
                Item::Ask { id, tool, .. } => Some((id.clone(), tool.title.clone())),
                _ => None,
            })
            .unwrap()
    });
    assert_eq!(card_title.as_deref(), Some("ZBig: write_item"));
    chat.update(cx, |s, cx| s.answer(&ask_id, Answer::Once, cx))
        .unwrap();
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    let ran: Value = serde_json::from_str(&chat.read_with(cx, |s, _| {
        s.items
            .iter()
            .rev()
            .find_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap()
    }))
    .unwrap();
    assert_eq!(ran["result"]["isError"], false);
    assert_eq!(ran["result"]["content"][0]["text"], "wrote:k=v");

    // Read-only deferred tool runs at once without confirmation.
    let before = chat.read_with(cx, |s, _| s.items.len());
    let read_docs = call(
        &chat,
        "detached_tool",
        json!({"op": "call", "tool": "docs__read_item", "arguments": {"key": "d1"}}),
        cx,
    );
    assert_eq!(read_docs["isError"], false);
    assert_eq!(read_docs["content"][0]["text"], "read:d1");
    assert!(cx.read(|cx| asked(&chat, before, cx)).is_none());

    // Turning off a plugin removes its tools from the next tools/list and refuses calls.
    chat.update(cx, |s, _| {
        s.set_plugin_filter(PluginFilter::Exclude(BTreeSet::from(["a1".into()])));
    });
    let after_a1_off = list_names(&chat, cx);
    assert!(
        !after_a1_off.iter().any(|n| n.starts_with("a1__")),
        "{after_a1_off:?}"
    );
    assert!(after_a1_off.contains(&"zbig__read_item".into()));
    assert!(after_a1_off.contains(&"detached_tool".into()));
    let refused = call(&chat, "a1__read_item", json!({"key": "x"}), cx);
    assert_eq!(refused["isError"], true);
    assert!(
        refused["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("off for this session")
    );

    // Turning off `docs` leaves 12 direct tools (a2..a6 + zbig) and removes `detached_tool`.
    chat.update(cx, |s, _| {
        s.set_plugin_filter(PluginFilter::Exclude(BTreeSet::from([
            "a1".into(),
            "docs".into(),
        ])));
    });
    let after_docs_off = list_names(&chat, cx);
    assert!(!after_docs_off.contains(&"detached_tool".into()));

    // `work` with `plugins` limits the worker's tools; omitting `plugins` inherits the parent's selection.
    f.list(cx);
    let ws = cx.update(|cx| Workspace::get(cx).id().unwrap().to_string());
    let tree = f.dir.path().join("worker-tree");
    out(
        &f.core.env(),
        Path::new(&f.repo),
        &[
            "worktree",
            "add",
            "-b",
            "worker-tree",
            tree.to_str().unwrap(),
        ],
        Git::Write,
    )
    .unwrap();
    let set = detached_core::sessions::adopt(&f.core, &ws, "Room", &[tree.display().to_string()])
        .unwrap();
    let checkout = set.members[0].path.clone();
    detached_core::council::marks::mark_repo(&f.core, &f.repo).unwrap();
    let changed = cx.update(|cx| crate::agents::set_council(cx, CouncilStart::Free));
    assert!(cx.foreground_executor().block_test(changed));
    cx.update(|cx| {
        crate::workset::publish(&crate::calls::ScopeId::local(ws.clone()), Some(&set), cx);
    });

    let mut spec = Spec::new(f.provider, &checkout, Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let conductor = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    wait_until(cx, |cx| conductor.read(cx).state == State::Idle);

    let _held = hold_sessions(cx);
    let run_worker = |work: Value, cx: &mut TestAppContext| -> Vec<String> {
        let reply = turn(&conductor, &format!("act {work}"), cx);
        // The report of the worker before may wake the agent in the same turn.
        let mut said = serde_json::Deserializer::from_str(&reply).into_iter::<Value>();
        let launched = said.next().and_then(|v| v.ok());
        let launched = launched.unwrap_or_else(|| panic!("no answer in {reply}"));
        let worker_id = launched["worker"].as_str().unwrap().to_owned();
        let worker = cx
            .update(|cx| all(cx).find(|s| s.read(cx).id.as_deref() == Some(worker_id.as_str())))
            .unwrap();
        wait_until(cx, |cx| {
            matches!(worker.read(cx).state, State::Ended(_))
                && conductor.read(cx).state == State::Idle
                && !conductor.read(cx).busy()
                && conductor.read(cx).wake_due.is_none()
        });
        let worker_text = worker.read_with(cx, |s, _| {
            s.items
                .iter()
                .rev()
                .find_map(|i| match i {
                    Item::Text(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap()
        });
        let worker_listed: Value = serde_json::from_str(&worker_text).unwrap();
        worker_listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };

    // Worker limited to `["a1"]` sees only `a1__*` and no other plugins or `detached_tool`.
    let worker_tools = run_worker(
        json!({
            "action": "work",
            "args": {"repo": checkout, "brief": "fake: mcp", "plugins": ["a1"]}
        }),
        cx,
    );
    assert_eq!(
        worker_tools,
        [
            "detached_read",
            "detached_act",
            "a1__read_item",
            "a1__write_item"
        ]
    );

    // Worker with `plugins: []` gets no plugin tools and no `detached_tool`.
    let none_tools = run_worker(
        json!({
            "action": "work",
            "args": {"repo": checkout, "brief": "fake: mcp", "plugins": []}
        }),
        cx,
    );
    assert_eq!(none_tools, ["detached_read", "detached_act"]);

    // Turning off `a1` on the conductor and launching a worker without `plugins` inherits the conductor's selection.
    conductor.update(cx, |s, _| {
        s.set_plugin_filter(PluginFilter::Exclude(BTreeSet::from(["a1".into()])));
    });
    let inherit_tools = run_worker(
        json!({
            "action": "work",
            "args": {"repo": checkout, "brief": "fake: mcp"}
        }),
        cx,
    );
    assert!(
        !inherit_tools.iter().any(|t| t.starts_with("a1__")),
        "{inherit_tools:?}"
    );
    assert!(
        inherit_tools.contains(&"zbig__read_item".into()),
        "{inherit_tools:?}"
    );
    assert!(
        inherit_tools.contains(&"detached_tool".into()),
        "{inherit_tools:?}"
    );

    // A worker cannot re-enable a plugin (`a1`) disabled on its conductor.
    let narrowed_tools = run_worker(
        json!({
            "action": "work",
            "args": {"repo": checkout, "brief": "fake: mcp", "plugins": ["a1", "a2"]}
        }),
        cx,
    );
    assert_eq!(
        narrowed_tools,
        [
            "detached_read",
            "detached_act",
            "a2__read_item",
            "a2__write_item"
        ]
    );

    // `Chat::toggle_plugin` rejects a live worker session without changing its plugin filter.
    let live_worker = cx.update(|cx| {
        let mut spec = Spec::new(f.provider, &checkout, Kind::Chat);
        spec.mode = Mode::Auto.as_str().into();
        let filter = PluginFilter::Allow(BTreeSet::from(["a2".into()]));
        Session::open_with(
            spec,
            None,
            OpenOpts {
                workset: Some((ws.clone(), set.id.clone())),
                worker: Some(Worker::Brief),
                plugins: filter,
                ..OpenOpts::default()
            },
            cx,
        )
    });
    wait_until(cx, |cx| live_worker.read(cx).state == State::Idle);
    let worker_chat = cx.update(|cx| {
        let chat = crate::chat::local(ws.clone(), set.id.clone(), checkout.clone(), 9, vec![], cx);
        chat.update(cx, |c, cx| c.attach_worker(live_worker.clone(), cx));
        chat
    });
    assert!(
        worker_chat
            .update(cx, |c, cx| c.toggle_plugin("a1".into(), cx))
            .is_err()
    );
    assert_eq!(
        live_worker.read_with(cx, |s, _| s.plugin_filter()),
        PluginFilter::Allow(BTreeSet::from(["a2".into()]))
    );
    live_worker.update(cx, |s, cx| s.close(End::Closed, cx));
    wait_until(cx, |cx| {
        matches!(live_worker.read(cx).state, State::Ended(_))
    });

    // The worker of a task has what its lead has.
    detached_core::processes::save(
        &f.core,
        Path::new(&f.repo),
        &detached_core::processes::Definition {
            name: detached_core::processes::gate::NAME.into(),
            command: "git --version".into(),
            agents: detached_core::processes::Agents::Start,
            ..Default::default()
        },
    )
    .unwrap();
    let track = json!({"action": "track", "args": {"items": [{
        "title": "Step",
        "paths": ["step.txt"],
        "brief": "fake: mcp; wait seen; write step.txt done; commit step; report-step Done",
    }]}});
    let root = detached_core::sessions::chat_root(&f.core, &ws, &set.id).unwrap();
    let mut spec = Spec::new(f.provider, root.join("chat").to_str().unwrap(), Kind::Chat);
    spec.mode = Mode::Auto.as_str().into();
    let lead = cx.update(|cx| {
        Session::open_in_workset(spec, None, vec![], (ws.clone(), set.id.clone()), cx)
    });
    lead.update(cx, |s, _| {
        s.set_plugin_filter(PluginFilter::Exclude(BTreeSet::from(["a1".into()])));
    });
    wait_until(cx, |cx| lead.read(cx).state == State::Idle);
    turn(&lead, &act_prompt(&track), cx);
    let steps = |cx: &App| all(cx).find(|s| matches!(s.read(cx).worker, Some(Worker::Step(_))));
    wait_until(cx, |cx| steps(cx).is_some());
    let step_worker = cx.read(steps).unwrap();
    std::fs::write(f.dir.path().join("claude-config/seen"), "").unwrap();
    wait_until(cx, |cx| {
        matches!(step_worker.read(cx).state, State::Ended(_))
    });
    let step_text = step_worker.read_with(cx, |s, _| {
        s.items
            .iter()
            .find_map(|i| match i {
                Item::Text(t) if t.contains("\"tools\"") => Some(t.clone()),
                _ => None,
            })
            .unwrap()
    });
    let step_listed: Value = serde_json::from_str(&step_text).unwrap();
    let step_tools: Vec<String> = step_listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert!(
        step_tools.contains(&"a2__read_item".into())
            && !step_tools.iter().any(|t| t.starts_with("a1__")),
        "{step_tools:?}"
    );
}

#[gpui::test]
fn stopping_a_session_cancels_a_plugin_mcp_call_and_keeps_the_server_running(
    cx: &mut TestAppContext,
) {
    use detached_core::plugins::{self, Scope as PluginScope};

    let f = boot(cx, &[]);
    let core = cx.read(|cx| crate::core(cx).clone());
    let bin = f.dir.path().join("mcp-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    {
        let mut env = core.env.write().unwrap();
        let old = env.path.clone();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    }
    let install = |id: &str, name: &str| {
        let src = f.dir.path().join(format!("plugin-{id}"));
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"{id}\"\nname = \"{name}\"\n[mcp]\nrun = [\"fake-mcp\"]\n"
            ),
        )
        .unwrap();
        let p = plugins::install(&core, &src, &PluginScope::Global).unwrap();
        plugins::set_on(&core, &p, true).unwrap();
        plugins::accept(&core, &p).unwrap();
        p
    };
    let p = install("stop", "Stop");
    let fresh = install("fresh", "Fresh");
    let log = plugins::mcp::log_path(&core, &p.scope, &p.manifest.id);

    let chat = open(&f, Kind::Chat, cx);
    let pid1 = call(&chat, "stop__read_item", json!({"key": "pid"}), cx)["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();

    let wait_msg = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": {"name": "stop__read_item", "arguments": {"key": "wait_cancel"}},
    });
    chat.update(cx, |s, cx| s.prompt(format!("mcp {wait_msg}"), cx));
    wait_until(cx, |_| {
        std::fs::read_to_string(&log)
            .map(|s| s.contains("fake_mcp waiting"))
            .unwrap_or(false)
    });
    chat.update(cx, |s, cx| s.cancel(cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);
    wait_until(cx, |_| {
        std::fs::read_to_string(&log)
            .map(|s| s.contains("fake_mcp cancelled"))
            .unwrap_or(false)
    });

    // While still idle after Stop, uncached plugins warm in the background and list normally.
    let tools = chat.read_with(cx, |s, _| s.spec.tools.clone().unwrap());
    let _ = tools(json!({"jsonrpc": "2.0", "id": 10, "method": "tools/list"}));
    wait_until(cx, |_| plugins::mcp::cached_tools(&core, &fresh).is_some());
    let listed = tools(json!({"jsonrpc": "2.0", "id": 11, "method": "tools/list"}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(names.contains(&"fresh__read_item"), "{names:?}");
    assert!(names.contains(&"stop__read_item"), "{names:?}");

    let pid2 = call(&chat, "stop__read_item", json!({"key": "pid"}), cx)["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(pid2, pid1);
    core.stop_plugins();
}

#[gpui::test]
fn deleting_a_live_busy_session_stops_it_first_and_deletes_cleanly(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let spec = f.spec(Kind::Chat);
    let chat = open(&f, Kind::Chat, cx);
    assert_eq!(turn(&chat, "hello", cx), "said hello");
    let id = chat.read_with(cx, |s, _| s.id.clone().unwrap());
    assert!(
        backend::direct()
            .past(&f.core, &spec)
            .unwrap()
            .iter()
            .any(|p| p.id == id)
    );
    let past = cx.update(|cx| resource::Interest::new(past_of(&CLAUDE, &f.repo, cx), cx));
    let lists = |cx: &App| {
        let past = past.resource().read(cx).value.as_ref()?;
        Some(past.iter().any(|p| p.id == id))
    };
    wait_until(cx, |cx| lists(cx) == Some(true));

    chat.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Running);
    assert!(cx.read(|cx| cx.global::<Sessions>().open.contains_key(&id)));

    let deleting = cx.read(|cx| delete(spec.clone(), id.clone(), cx));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(deleting).unwrap();

    assert_eq!(
        chat.read_with(cx, |s, _| s.state.clone()),
        State::Ended(End::Closed)
    );
    assert!(!cx.read(|cx| cx.global::<Sessions>().open.contains_key(&id)));
    assert!(!chat_index::owned(&f.core, &id, CLAUDE.id));
    assert!(
        backend::direct()
            .past(&f.core, &spec)
            .unwrap()
            .iter()
            .all(|p| p.id != id)
    );
    wait_until(cx, |cx| lists(cx) == Some(false));
}

#[gpui::test]
fn slow_plugin_server_does_not_block_tools_list_and_notifies_when_ready(cx: &mut TestAppContext) {
    use std::sync::mpsc;

    use detached_core::plugins::{self, Scope as PluginScope};

    let f = boot(cx, &[]);
    let core = cx.read(|cx| crate::core(cx).clone());
    let bin = f.dir.path().join("mcp-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    {
        let mut env = core.env.write().unwrap();
        let old = env.path.clone();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    }

    let gate = f.dir.path().join("list.gate");
    let src = f.dir.path().join("plugin-slow");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        format!(
            "detached = 2\nid = \"slow\"\nname = \"Slow\"\n\
             [mcp]\nrun = [\"fake-mcp\", \"--list-gate={}\"]\n",
            gate.display().to_string().replace('\\', "\\\\")
        ),
    )
    .unwrap();
    let p = plugins::install(&core, &src, &PluginScope::Global).unwrap();
    plugins::set_on(&core, &p, true).unwrap();
    plugins::accept(&core, &p).unwrap();
    let log = plugins::mcp::log_path(&core, &p.scope, &p.manifest.id);

    let chat = open(&f, Kind::Chat, cx);
    let tools = chat.read_with(cx, |s, _| s.spec.tools.clone().unwrap());
    let (tx, rx) = mpsc::channel();
    let _sub = detached_core::host::subscribe(&tools, move |note| {
        let _ = tx.send(note);
    })
    .expect("host notification subscription");

    // First tools/list returns built-in tools immediately without waiting on the gated server.
    let first = tools(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let first_names: Vec<&str> = first["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(first_names, ["detached_read", "detached_act"]);

    // Wait until the background warmup has reached the gated tools/list on fake-mcp.
    wait_until(cx, |_| {
        std::fs::read_to_string(&log)
            .map(|s| s.contains("fake_mcp list-waiting"))
            .unwrap_or(false)
    });

    // Stopping a running turn must not cancel session-lifetime warmup.
    chat.update(cx, |s, cx| s.prompt("stall".into(), cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Running);
    chat.update(cx, |s, cx| s.cancel(cx));
    wait_until(cx, |cx| chat.read(cx).state == State::Idle);

    // Release the gate; host emits notifications/tools/list_changed and subsequent tools/list has the plugin's tools.
    std::fs::write(&gate, "go").unwrap();
    let limit = detached_core::testutil::scaled(std::time::Duration::from_secs(5));
    let note = rx.recv_timeout(limit).unwrap();
    assert_eq!(note["method"], "notifications/tools/list_changed");

    let second = tools(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let second_names: Vec<&str> = second["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(second_names.contains(&"detached_read"), "{second_names:?}");
    assert!(second_names.contains(&"detached_act"), "{second_names:?}");
    assert!(
        second_names.contains(&"slow__read_item"),
        "{second_names:?}"
    );
    assert!(
        second_names.contains(&"slow__write_item"),
        "{second_names:?}"
    );
    core.stop_plugins();
}

#[gpui::test]
fn failing_plugin_server_raises_one_activity_notice(cx: &mut TestAppContext) {
    use detached_core::plugins::{self, Scope as PluginScope};

    let f = boot(cx, &[]);
    let core = cx.read(|cx| crate::core(cx).clone());
    let bin = f.dir.path().join("mcp-bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        detached_core::testutil::fake_mcp(),
        bin.join(format!("fake-mcp{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    {
        let mut env = core.env.write().unwrap();
        let old = env.path.clone();
        env.path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&old)))
            .unwrap()
            .into_string()
            .unwrap();
    }

    let src = f.dir.path().join("plugin-broken");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("plugin.toml"),
        "detached = 2\nid = \"broken\"\nname = \"Broken Plugin\"\n\
         [mcp]\nrun = [\"fake-mcp\", \"--reject-init\"]\n",
    )
    .unwrap();
    let p = plugins::install(&core, &src, &PluginScope::Global).unwrap();
    plugins::set_on(&core, &p, true).unwrap();
    plugins::accept(&core, &p).unwrap();

    let chat = open(&f, Kind::Chat, cx);
    let tools = chat.read_with(cx, |s, _| s.spec.tools.clone().unwrap());

    // First tools/list answers with built-in tools and warms Broken Plugin in the background.
    let first = tools(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let names: Vec<&str> = first["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names, ["detached_read", "detached_act"]);

    // Activity receives one notice with the plugin's name and error.
    let matches_broken = |cx: &App| {
        crate::activity::Activity::global(cx)
            .read(cx)
            .notices
            .iter()
            .filter(|n| {
                n.title.contains("Broken Plugin")
                    && n.body
                        .as_deref()
                        .is_some_and(|b| b.contains("initialize is not supported"))
            })
            .count()
    };
    wait_until(cx, |cx| matches_broken(cx) == 1);

    // Repeating tools/list must not raise a second notice for the same failing plugin.
    let _ = tools(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let log = plugins::mcp::log_path(&core, &p.scope, &p.manifest.id);
    wait_until(cx, |_| {
        std::fs::read_to_string(&log)
            .map(|s| s.matches("mcp start error").count() >= 2)
            .unwrap_or(false)
    });
    cx.run_until_parked();
    assert_eq!(cx.read(matches_broken), 1);
    core.stop_plugins();
}

#[gpui::test]
fn agents_read_the_names_of_chats_and_first_words_where_there_is_none(cx: &mut TestAppContext) {
    let f = boot(cx, &[]);
    let (named, other) = (open(&f, Kind::Chat, cx), open(&f, Kind::Chat, cx));
    turn(&named, "say hi", cx);
    turn(&other, "say ho", cx);
    let id = named.read_with(cx, |s, _| s.id.clone().unwrap());
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let done = cx.read(|cx| scope.retitle_chat(cx, id.clone(), "Payments".into()));
    cx.foreground_executor().block_test(done).unwrap();
    wait_until(cx, |cx| crate::chat::entry_title(&id, cx).is_some());
    let said = call(
        &other,
        "detached_read",
        json!({"query": "{ sessions { title } }"}),
        cx,
    );
    let said = said["content"][0]["text"].as_str().unwrap();
    assert!(
        said.contains("Payments") && said.contains("say ho"),
        "{said}"
    );
    assert!(!said.contains("say hi"), "{said}");
}
