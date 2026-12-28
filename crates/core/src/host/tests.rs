use std::sync::Mutex;

use super::*;

fn call(tools: &Tools, name: &str, arguments: Value) -> Value {
    let m = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}});
    tools(m)["result"].clone()
}

#[test]
fn a_mission_s_read_tool_advertises_the_playbooks() {
    let description = |role| {
        let tools = server_as(role, |_| Ok(Value::Null));
        tools(json!({"id": 1, "method": "tools/list"}))["result"]["tools"][0]["description"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(description(Role::Mission).contains(r#"{ playbook(name: "conductor") }"#));
    assert!(!description(Role::Session).contains("mission conductor"));
}

fn backtick_calls(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'`'
                && let Some(end) = line[i + 1..].find('`')
            {
                let name = &line[i + 1..i + 1 + end];
                let after = i + 1 + end + 1;
                if !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    && bytes.get(after) == Some(&b'(')
                {
                    out.push(name);
                }
                i = after;
            } else {
                i += 1;
            }
        }
    }
    out
}

#[test]
fn the_cookbook_s_actions_exist_with_their_required_args() {
    let schema_of = |role: Role, name: &Value| {
        let listed = tools(role);
        let act = listed["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == ACT)
            .unwrap()["inputSchema"]["properties"]
            .clone();
        let names = act["action"]["enum"].as_array().unwrap();
        let i = names.iter().position(|n| n == name)?;
        Some(act["args"]["anyOf"][i].clone())
    };
    let book = crate::playbooks::load("cookbook", None).unwrap();
    let texts: Vec<(&str, String, &[Role])> = vec![
        (
            "conductor",
            crate::playbooks::load("conductor", None).unwrap(),
            &[Role::Mission],
        ),
        (
            "work",
            crate::playbooks::load("work", None).unwrap(),
            &[Role::Session],
        ),
        (
            "brainstorm",
            crate::playbooks::load("brainstorm", None).unwrap(),
            &[Role::Chat],
        ),
        (
            "plan-review",
            crate::playbooks::load("plan-review", None).unwrap(),
            &[Role::Chat],
        ),
        ("cookbook", book.clone(), &[Role::Mission, Role::Session]),
        ("common", crate::playbooks::COMMON.into(), &[Role::Worker]),
        ("step", crate::playbooks::STEP.into(), &[Role::Step]),
    ];
    let mut total_blocks = 0;
    for (source, text, roles) in &texts {
        for block in text
            .split("```json\n")
            .skip(1)
            .map(|b| b.split("```").next().unwrap())
        {
            total_blocks += 1;
            let call: Value =
                serde_json::from_str(block).unwrap_or_else(|e| panic!("{source}: {block}{e}"));
            let schema = roles
                .iter()
                .find_map(|&r| schema_of(r, &call["action"]))
                .unwrap_or_else(|| panic!("{source}: no such action for {roles:?}: {block}"));
            for key in schema["required"].as_array().unwrap() {
                let key = key.as_str().unwrap();
                assert!(
                    call["args"].get(key).is_some(),
                    "{source}: {block} lacks {key}"
                );
            }
            if let Some(props) = schema["properties"].as_object()
                && let Some(given) = call["args"].as_object()
            {
                for key in given.keys() {
                    assert!(
                        props.contains_key(key),
                        "{source}: {block} has unknown arg {key}"
                    );
                }
            }
            serde_json::from_value::<Act>(call).unwrap_or_else(|e| panic!("{source}: {block}{e}"));
        }
        for name in backtick_calls(text) {
            let exists = roles.iter().any(|&r| schema_of(r, &json!(name)).is_some());
            assert!(exists, "{source}: `{name}`( is not an action for {roles:?}");
        }
    }
    assert!(total_blocks > 10);
    assert_eq!(backtick_calls("use `work`(a) not `x` (b)"), vec!["work"]);

    let listed = tools(Role::Mission);
    let read = listed["tools"][0]["description"].as_str().unwrap();
    let act = listed["tools"][1]["description"].as_str().unwrap();
    for entry in [read, act, crate::backend::SESSION_CHAT_INSTRUCTIONS] {
        assert!(entry.contains(r#"playbook(name: "conductor")"#));
    }
    assert!(crate::backend::SESSION_CHAT_INSTRUCTIONS.contains("Auto and Full"));
    let opening = book
        .split("## Look around")
        .next()
        .unwrap()
        .replace('\n', " ");
    assert!(opening.contains("In Auto or Full routine actions run at once"));

    let track = schema_of(Role::Mission, &json!("track")).unwrap();
    assert_eq!(
        track["properties"]["items"]["items"]["properties"]["title"]["description"],
        "the result in the owner's words, up to eight words"
    );
}

#[test]
fn assemble_lists_its_schema_and_passes_the_requested_branch_overrides() {
    let tools = server_as(Role::Session, |call| match call {
        Call::Act(act @ Act::Assemble(_)) => Ok(json!(act)),
        _ => Err("Expected assemble".into()),
    });
    let schema = tools(json!({"id": 1, "method": "tools/list"}));
    let actions = schema["result"]["tools"][1]["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(actions.contains(&json!("assemble")));
    let args = json!({"action": "assemble", "args": {"branch": "topic",
        "repos": [{"repo": "/api", "branch": "api/topic", "base": "origin/main"}]}});
    let answer = call(&tools, ACT, args.clone());
    assert_eq!(answer["isError"], false);
    let sent: Value = serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(sent, args);
}

#[test]
fn the_gate_action_takes_only_the_checkout_path() {
    let tools = server(|call| match call {
        Call::Act(Act::Gate(gate)) => Ok(json!(gate.repo)),
        _ => Err("Expected gate".into()),
    });
    let described = tools(json!({"id": 1, "method": "tools/list"}));
    let action = &described["result"]["tools"][1];
    let actions = action["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(actions.contains(&json!("gate")));
    assert!(action["description"].as_str().unwrap().contains("logQuery"));
    let args = json!({"action": "gate", "args": {"repo": "/api"}});
    assert_eq!(call(&tools, ACT, args)["content"][0]["text"], "/api");
    let omitted = json!({"action": "gate", "args": {}});
    assert_eq!(call(&tools, ACT, omitted)["isError"], false);
    let extra = json!({"action": "gate", "args": {"repo": "/api", "command": "echo replaced"}});
    assert_eq!(call(&tools, ACT, extra)["isError"], true);
}

#[test]
fn work_is_advertised_to_session_chats_and_requires_a_checkout_and_brief() {
    let server = |role| {
        server_as(role, |call| match call {
            Call::Act(act @ Act::Work(_)) => Ok(json!(act)),
            _ => Err("Expected work".into()),
        })
    };
    for (role, session, work) in [
        (Role::Chat, false, false),
        (Role::Session, true, true),
        (Role::Mission, true, false),
    ] {
        let listed = server(role)(json!({"id": 1, "method": "tools/list"}));
        let tool = &listed["result"]["tools"][1];
        let actions = tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(actions.contains(&json!("work")), work);
        assert_eq!(actions.contains(&json!("answer")), session);
        let description = tool["description"].as_str().unwrap();
        assert_eq!(
            description.contains("mission conductor"),
            role == Role::Mission
        );
    }
    let tools = server(Role::Session);
    let answer = |args| serde_json::from_value::<Act>(json!({"action": "answer", "args": args}));
    assert!(answer(json!({"ask": "a1", "allow": false, "reason": "Not in the brief"})).is_ok());
    assert!(answer(json!({"ask": "a1"})).is_err());
    let args =
        json!({"action": "work", "args": {"repo": "/checkout", "brief": "Change it\nCheck it"}});
    let answer = call(&tools, ACT, args.clone());
    assert_eq!(answer["isError"], false);
    let got: Value = serde_json::from_str(answer["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(got, args);
    let missing = json!({"action": "work", "args": {"repo": "/checkout"}});
    assert_eq!(call(&tools, ACT, missing)["isError"], true);
    let default_repo = json!({"action": "work", "args": {"brief": "Change it"}});
    assert_eq!(call(&tools, ACT, default_repo)["isError"], false);
    let mut scoped = args;
    scoped["args"]["scope"] = json!({
        "items": 1, "files": 2, "repos": 1, "owner_decisions": 1, "fits_context": true
    });
    let sent = call(&tools, ACT, scoped.clone());
    let got: Value = serde_json::from_str(sent["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(got, scoped);
    scoped["args"]["scope"]["duration_ms"] = json!(1_000);
    assert_eq!(call(&tools, ACT, scoped)["isError"], true);
    let extra = json!({"action": "work", "args": {"repo": "/checkout", "brief": "Check it",
        "mode": "full"}});
    assert_eq!(call(&tools, ACT, extra)["isError"], true);
}

#[test]
fn define_lists_its_schema_and_refuses_unknown_fields() {
    let tools = server(|call| match call {
        Call::Act(Act::Define(d)) => Ok(json!([d.name, d.folder, d.ready])),
        _ => Err("Expected define".into()),
    });
    let listed = tools(json!({"id": 1, "method": "tools/list"}));
    let act = &listed["result"]["tools"][1]["inputSchema"]["properties"];
    let names = act["action"]["enum"].as_array().unwrap();
    let i = names.iter().position(|n| n == "define").unwrap();
    assert_eq!(
        act["args"]["anyOf"][i]["required"],
        json!(["name", "command"])
    );
    let args = json!({"action": "define", "args": {"repo": "/api", "name": "dev",
        "command": "npm run dev", "ready": "listening"}});
    let answer = call(&tools, ACT, args);
    assert_eq!(answer["content"][0]["text"], r#"["dev",null,"listening"]"#);
    let omitted = json!({"action": "define", "args": {"name": "dev", "command": "npm run dev"}});
    assert_eq!(call(&tools, ACT, omitted)["isError"], false);
    let extra = json!({"action": "define", "args": {"repo": "/api", "name": "dev",
        "command": "npm run dev", "agents": "start"}});
    assert_eq!(call(&tools, ACT, extra)["isError"], true);
}

#[test]
fn every_action_has_words_for_the_chat() {
    for role in [Role::Session, Role::Mission, Role::Worker, Role::Step] {
        let listed = server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        let tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
        let actions = &tool["inputSchema"]["properties"]["action"]["enum"];
        for action in actions.as_array().unwrap() {
            let call = crate::backend::Tool {
                title: Some(ACT.into()),
                input: Some(json!({"action": action, "args": {}})),
                ..Default::default()
            };
            assert_ne!(call.own().unwrap().what, "Detached", "{action}");
        }
    }
}

#[test]
fn track_and_name_are_advertised_to_missions_alone() {
    for (role, mission) in [(Role::Session, false), (Role::Mission, true)] {
        let listed = server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
        let actions = &listed["result"]["tools"][1]["inputSchema"]["properties"]["action"];
        for act in ["track", "name"] {
            assert_eq!(
                actions["enum"].as_array().unwrap().contains(&json!(act)),
                mission
            );
        }
    }
    let tools = server_as(Role::Mission, |call| match call {
        Call::Act(act @ (Act::Track(_) | Act::Name(_))) => Ok(json!(act)),
        _ => Err("Expected track or name".into()),
    });
    let list = call(&tools, ACT, json!({"action": "track", "args": {}}));
    let got: Value = serde_json::from_str(list["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(got["args"], json!({"items": [], "remove": []}));
    let tick = json!({"action": "track", "args": {"items": [{"id": 2, "done": true}]}});
    assert_eq!(call(&tools, ACT, tick)["isError"], false);
    let extra = json!({"action": "track", "args": {"items": [{"id": 2, "status": "done"}]}});
    assert_eq!(call(&tools, ACT, extra)["isError"], true);
    let name = json!({"action": "name", "args": {"name": "Faster search"}});
    assert_eq!(call(&tools, ACT, name)["isError"], false);
    assert_eq!(
        call(&tools, ACT, json!({"action": "name", "args": {}}))["isError"],
        true
    );
}

#[test]
fn every_chat_may_title_itself() {
    for role in [Role::Chat, Role::Session, Role::Mission] {
        let tools = server_as(role, |call| match call {
            Call::Act(act @ Act::Title(_)) => Ok(json!(act)),
            _ => Err("Expected title".into()),
        });
        let listed = tools(json!({"id": 1, "method": "tools/list"}));
        let actions = &listed["result"]["tools"][1]["inputSchema"]["properties"]["action"];
        assert!(
            actions["enum"]
                .as_array()
                .unwrap()
                .contains(&json!("title"))
        );
        let title = json!({"action": "title", "args": {"title": "Faster search"}});
        assert_eq!(call(&tools, ACT, title)["isError"], false);
    }
}

#[test]
fn only_the_step_worker_lists_the_typed_step_report() {
    let worker = server_as(Role::Step, |call| match call {
        Call::Act(Act::ReportStep(report)) => {
            report.check()?;
            Ok(json!(report))
        }
        Call::Act(Act::Proc(_)) => Ok(Value::Null),
        _ => panic!("The step server dispatched a forbidden call"),
    });
    let list = json!({"id": 1, "method": "tools/list"});
    let schema = worker(list.clone());
    let tools = schema["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], ACT);
    assert_eq!(
        tools[0]["inputSchema"]["properties"]["action"]["enum"],
        json!(["proc", "report_step", "ask_lead"]),
    );
    let mission = server_as(Role::Mission, |_| Ok(Value::Null));
    let schema = mission(list);
    let actions = schema["result"]["tools"][1]["inputSchema"]["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    assert!(!actions.contains(&json!("report_step")));
    let mut args = json!({"action": "report_step", "args": {
        "sha": "ab".repeat(20), "summary": "Step finished"
    }});
    assert_eq!(call(&worker, ACT, args.clone())["isError"], false);
    args["args"]["sha"] = json!("HEAD");
    assert_eq!(call(&worker, ACT, args)["isError"], true);
    let proc = json!({"action": "proc", "args": {"op": "start", "repo": "/stage", "name": "dev"}});
    assert_eq!(call(&worker, ACT, proc)["isError"], false);
    assert_eq!(
        call(&worker, READ, json!({"query": "{ schema }"}))["isError"],
        true
    );
    let gate = json!({"action": "gate", "args": {"repo": "/stage"}});
    assert_eq!(call(&worker, ACT, gate)["isError"], true);
}

#[test]
fn answers_the_handshake_lists_two_tools_and_dispatches_their_calls() {
    let got = Arc::new(Mutex::new(vec![]));
    let seen = got.clone();
    let tools = server(move |c| {
        seen.lock().unwrap().push(c.clone());
        match c {
            Call::Read(q) if q == "{ bad }" => Err("refused: bad".into()),
            Call::Read(_) => Ok(json!({"data": {"schema": "type Query"}})),
            Call::Act(_) => Ok(json!("recorded")),
        }
    });
    let init = tools(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}}));
    assert_eq!(init["id"], 0);
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    let note = tools(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    assert_eq!(note["result"], json!({}));
    let list = tools(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}));
    let names: Vec<&str> = (list["result"]["tools"].as_array().unwrap().iter())
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [READ, ACT]);
    let read = call(&tools, READ, json!({"query": "{ schema }"}));
    assert_eq!(read["isError"], false);
    assert_eq!(
        read["content"][0]["text"],
        r#"{"data":{"schema":"type Query"}}"#
    );
    let refused = call(&tools, READ, json!({"query": "{ bad }"}));
    assert_eq!(refused["isError"], true);
    assert_eq!(refused["content"][0]["text"], "refused: bad");
    let done = json!({"action": "done", "args": {"nothing_found": true}});
    assert_eq!(call(&tools, ACT, done)["content"][0]["text"], "recorded");
    let bad = call(&tools, ACT, json!({"action": "done", "args": {}}));
    assert_eq!(bad["isError"], true);
    let said = bad["content"][0]["text"].as_str().unwrap();
    assert!(said.contains("nothing_found"), "{said}");
    let unknown = tools(json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}));
    assert_eq!(unknown["error"]["code"], -32601);
    let finding = json!({"action": "report_finding", "args": {"severity": "major",
        "class": "correctness", "title": "t", "body": "b", "file": "a.rs", "line": 3,
        "quote": "q", "lenses": []}});
    call(&tools, ACT, finding);
    let got = got.lock().unwrap();
    assert_eq!(got[0], Call::Read("{ schema }".into()));
    assert_eq!(
        got[2],
        Call::Act(Act::Done(Done {
            nothing_found: true,
            note: None
        }))
    );
    let Call::Act(f) = &got[3] else {
        panic!("{got:?}")
    };
    assert_eq!(f.name(), "report_finding");
}

#[test]
fn a_council_act_names_its_subject() {
    let act =
        |args: Value| serde_json::from_value::<Act>(json!({"action": "council", "args": args}));
    let Ok(Act::Council(c)) =
        act(json!({"mode": "review", "over": {"branch": {"branch": "feat/x"}}}))
    else {
        panic!()
    };
    assert!(
        act(json!({"mode": "review", "over": {"branch": {"branch": "feat/x"}}, "budget": 9}))
            .is_err()
    );
    let over = CouncilOver::Branch {
        branch: "feat/x".into(),
        base: None,
    };
    assert_eq!((c.over.clone(), c.repo.clone()), (over, None));
    assert_eq!(Act::Council(c).name(), "council");
    let mr = act(json!({"mode": "triage", "over": {"mr": 7}, "repo": "/r"}));
    assert!(matches!(mr, Ok(Act::Council(c)) if c.over == CouncilOver::Mr(7)));
    assert!(act(json!({"mode": "review", "over": {"tag": "v1"}})).is_err());
    let asked = act(
        json!({"mode": "gate", "over": {"mr": 7}, "intent": "i", "focus": "f",
        "paths": ["src"], "depth": "quick", "lenses": ["bugs"]}),
    );
    let Ok(Act::Council(c)) = asked else { panic!() };
    let depth = Some(crate::council::mode::Depth::Quick);
    assert_eq!(
        (c.depth, &c.paths[..], &c.lenses[..]),
        (depth, &["src".to_string()][..], &["bugs".to_string()][..])
    );
    assert!(act(json!({"mode": "gate", "over": {"mr": 7}, "depth": "huge"})).is_err());
    let listed = tools(Role::Chat);
    let schemas = &listed["tools"][1]["inputSchema"]["properties"]["args"]["anyOf"];
    let council = (schemas.as_array().unwrap().iter())
        .find(|s| s["properties"].get("intent").is_some())
        .unwrap();
    assert_eq!(
        council["required"],
        json!(["mode", "over", "intent", "focus"])
    );
    assert!(council["properties"].get("budget").is_none());
}

#[test]
fn an_outcome_argues_all_six_answers() {
    let mut args = json!({"recommend": "split", "accept": "a", "decline": "d", "defer": "f",
        "ask_author": "q", "split": "s", "duplicate": "none"});
    let act = |args: &Value| {
        serde_json::from_value::<Act>(json!({"action": "report_outcome", "args": args}))
    };
    let Ok(Act::ReportOutcome(o)) = act(&args) else {
        panic!("{:?}", act(&args))
    };
    assert_eq!(o.check(), Ok(()));
    assert_eq!(o.answers()[4], (Answer::Split, "s"));
    let blank = Outcome {
        ask_author: " ".into(),
        ..o
    };
    assert!(blank.check().unwrap_err().starts_with("Ask the author"));
    args.as_object_mut().unwrap().remove("duplicate");
    assert!(act(&args).unwrap_err().to_string().contains("duplicate"));
}

#[test]
fn a_rank_without_a_reason_is_refused() {
    let act =
        |args: Value| serde_json::from_value::<Act>(json!({"action": "report_rank", "args": args}));
    let Ok(Act::ReportRank(r)) =
        act(json!({"idea": "a-1", "value": 4, "cost": 2, "reason": "cheap"}))
    else {
        panic!()
    };
    assert_eq!(r.check(), Ok(()));
    let missing = act(json!({"idea": "a-1", "value": 4, "cost": 2}));
    assert!(missing.unwrap_err().to_string().contains("reason"));
    let blank = Rank {
        reason: " ".into(),
        ..r.clone()
    };
    assert!(blank.check().unwrap_err().contains("reason"));
    assert!(Rank { value: 6, ..r }.check().is_err());
    let s = Synthesis {
        recommendation: "Do it".into(),
        why: "\n".into(),
    };
    assert!(s.check().is_err());
}

#[test]
fn finish_session_is_advertised_to_session_and_mission_chats_alone() {
    for (role, expected) in [
        (Role::Chat, false),
        (Role::Session, true),
        (Role::Mission, true),
        (Role::Step, false),
    ] {
        let listed = server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
        let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(actions.contains(&json!("finish_session")), expected);
    }
    let tools = server_as(Role::Session, |call| match call {
        Call::Act(Act::FinishSession(a)) => Ok(json!({"force": a.force})),
        _ => Err("Expected finish_session".into()),
    });
    let clean = call(&tools, ACT, json!({"action": "finish_session", "args": {}}));
    assert_eq!(clean["isError"], false);
    assert_eq!(clean["content"][0]["text"], r#"{"force":false}"#);
    let forced = call(
        &tools,
        ACT,
        json!({"action": "finish_session", "args": {"force": true}}),
    );
    assert_eq!(forced["isError"], false);
    assert_eq!(forced["content"][0]["text"], r#"{"force":true}"#);
    let bad = call(
        &tools,
        ACT,
        json!({"action": "finish_session", "args": {"deleteBranch": true}}),
    );
    assert_eq!(bad["isError"], true);
}

#[test]
fn jira_action_is_listed_for_chats_and_hidden_from_council_participants() {
    for (role, expected) in [
        (Role::Chat, true),
        (Role::Session, true),
        (Role::Mission, true),
        (Role::Worker, false),
        (Role::Participant, false),
        (Role::Step, false),
    ] {
        let listed = server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
        let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(actions.contains(&json!("jira")), expected, "{role:?}");
        assert_eq!(actions.contains(&json!("tracker")), expected, "{role:?}");
    }
    let participant = server_as(Role::Participant, |_| Ok(Value::Null));
    let refused = call(
        &participant,
        ACT,
        json!({"action": "jira", "args": {"op": "transition", "key": "DET-1", "to": "Done"}}),
    );
    assert_eq!(refused["isError"], true);
    let refused_tracker = call(
        &participant,
        ACT,
        json!({"action": "tracker", "args": {"op": "transition", "key": "ENG-1", "to": "Done"}}),
    );
    assert_eq!(refused_tracker["isError"], true);

    let chat = server_as(Role::Chat, |call| match call {
        Call::Act(act @ (Act::Jira(_) | Act::Tracker(_))) => Ok(json!(act)),
        _ => Err("Expected tracker or jira".into()),
    });
    for action in ["jira", "tracker"] {
        for args in [
            json!({"op": "transition", "key": "DET-101", "to": "In Review"}),
            json!({"op": "comment", "key": "DET-101", "body": "Opened MR !1"}),
            json!({"op": "assign", "key": "DET-101", "assignee": "me"}),
            json!({"op": "assign", "key": "DET-101", "assignee": "none"}),
            json!({"op": "create", "project": "DET", "type": "Bug", "summary": "Fix it"}),
            json!({"op": "create", "project": "DET", "type": "Bug", "summary": "Fix it", "description": "Steps"}),
        ] {
            let res = call(&chat, ACT, json!({"action": action, "args": args}));
            assert_eq!(res["isError"], false, "{action}: {res}");
        }
    }
    let unknown = call(
        &chat,
        ACT,
        json!({"action": "jira", "args": {"op": "comment", "key": "DET-101", "body": "x", "extra": 1}}),
    );
    assert_eq!(unknown["isError"], true);
}

#[test]
fn prompts_list_and_get_expose_skills_and_read_description_mentions_skills() {
    let server = server(|call| match call {
        Call::Read(q) if q.contains("name: \"find-docs\"") => Ok(json!({
            "data": {"skills": [{"name": "find-docs", "description": "Search docs", "body": "Search Outline first."}]}
        })),
        Call::Read(q) if q.contains("name: \"missing\"") => Ok(json!({"data": {"skills": []}})),
        Call::Read(q) if q.contains("skills") => Ok(json!({
            "data": {"skills": [{"name": "find-docs", "description": "Search docs"}]}
        })),
        _ => Err("unexpected".into()),
    });
    let init = server(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}}));
    assert_eq!(init["result"]["capabilities"]["prompts"], json!({}));
    let listed_tools = server(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    let read_desc = listed_tools["result"]["tools"][0]["description"]
        .as_str()
        .unwrap();
    assert!(read_desc.contains("skills(query:"), "{read_desc}");

    let list = server(json!({"jsonrpc": "2.0", "id": 3, "method": "prompts/list"}));
    assert_eq!(
        list["result"]["prompts"],
        json!([{"name": "find-docs", "description": "Search docs"}])
    );

    let got = server(json!({"jsonrpc": "2.0", "id": 4, "method": "prompts/get",
        "params": {"name": "find-docs"}}));
    assert_eq!(got["result"]["description"], "Search docs");
    assert_eq!(
        got["result"]["messages"],
        json!([{"role": "user", "content": {"type": "text", "text": "Search Outline first."}}])
    );

    let missing = server(json!({"jsonrpc": "2.0", "id": 5, "method": "prompts/get",
        "params": {"name": "missing"}}));
    assert_eq!(missing["error"]["code"], -32602);

    let step = server_as(Role::Step, |_| Ok(Value::Null));
    let step_init = step(json!({"jsonrpc": "2.0", "id": 6, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}}));
    assert!(step_init["result"]["capabilities"].get("prompts").is_none());
    let step_prompts = step(json!({"jsonrpc": "2.0", "id": 7, "method": "prompts/list"}));
    assert_eq!(step_prompts["error"]["code"], -32601);

    let failing = super::server(|_| {
        Ok(json!({
            "data": {"skills": null},
            "errors": [{"message": "skills did not load in time"}]
        }))
    });
    let list_err = failing(json!({"jsonrpc": "2.0", "id": 8, "method": "prompts/list"}));
    assert_eq!(list_err["error"]["code"], -32603);
    assert_eq!(list_err["error"]["message"], "skills did not load in time");
    let get_err = failing(json!({"jsonrpc": "2.0", "id": 9, "method": "prompts/get",
        "params": {"name": "find-docs"}}));
    assert_eq!(get_err["error"]["code"], -32603);
    assert_eq!(get_err["error"]["message"], "skills did not load in time");
}

#[test]
fn forge_is_advertised_to_chats_and_withheld_from_participants_and_steps() {
    for (role, expected) in [
        (Role::Chat, true),
        (Role::Session, true),
        (Role::Mission, true),
        (Role::Worker, false),
        (Role::Participant, false),
        (Role::Step, false),
    ] {
        let listed = server_as(role, |_| Ok(Value::Null))(json!({"id": 1, "method": "tools/list"}));
        let tools = listed["result"]["tools"].as_array().unwrap();
        let act_tool = tools.iter().find(|t| t["name"] == ACT).unwrap();
        let actions = act_tool["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(actions.contains(&json!("forge")), expected, "role {role:?}");
        assert_eq!(
            act_tool["description"]
                .as_str()
                .unwrap()
                .contains("`forge`"),
            expected,
            "description for {role:?}"
        );
    }
    let participant = server_as(Role::Participant, |_| Ok(Value::Null));
    let reply =
        json!({"action": "forge", "args": {"op": "reply", "mr": 1, "thread": "t1", "body": "ok"}});
    assert_eq!(call(&participant, ACT, reply.clone())["isError"], true);

    let chat = server_as(Role::Chat, |c| match c {
        Call::Act(Act::Forge(f)) => Ok(json!(f)),
        _ => Err("Expected forge".into()),
    });
    assert_eq!(call(&chat, ACT, reply)["isError"], false);
    let extra =
        json!({"action": "forge", "args": {"op": "merge", "mr": 1, "delete_source_branch": true}});
    assert_eq!(call(&chat, ACT, extra)["isError"], true);
}

#[test]
fn broker_enforces_direct_budget_searches_cached_and_dispatches_calls() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crate::plugins::Exposure;
    use crate::plugins::mcp::ToolInfo;

    struct MockPlugins {
        tools: Vec<PluginTool>,
        live_lists: AtomicUsize,
        called: Mutex<Vec<(String, String, Value)>>,
    }

    impl PluginHost for MockPlugins {
        fn list(&self) -> Vec<PluginTool> {
            self.live_lists.fetch_add(1, Ordering::SeqCst);
            self.tools.clone()
        }

        fn list_cached(&self) -> Vec<PluginTool> {
            self.tools.clone()
        }

        fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String> {
            self.called
                .lock()
                .unwrap()
                .push((prefix.into(), tool.into(), arguments.clone()));
            Ok(json!({
                "content": [{"type": "text", "text": format!("{prefix}:{tool}:{arguments}")}],
                "isError": false,
            }))
        }
    }

    let make =
        |plugin: &str, prefix: &str, exposure: Exposure, name: &str, read_only: bool| PluginTool {
            plugin: plugin.into(),
            prefix: prefix.into(),
            exposure,
            tool: ToolInfo {
                name: name.into(),
                description: format!("Run {name} in {plugin}"),
                input_schema: json!({"type": "object", "properties": {"id": {"type": "string"}}}),
                read_only,
                always_confirm: false,
            },
        };

    // 12 direct tools: all direct, no detached_tool.
    let twelve: Vec<_> = (1..=12)
        .map(|i| make("alpha", "alpha", Exposure::Direct, &format!("t{i}"), true))
        .collect();
    let host = Arc::new(MockPlugins {
        tools: twelve.clone(),
        live_lists: AtomicUsize::new(0),
        called: Mutex::new(vec![]),
    });
    let srv = server_with(Role::Chat, Some(host), |_| Ok(Value::Null));
    let listed = srv(json!({"id": 1, "method": "tools/list"}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2 + 12);
    assert!(!names.contains(&TOOL));

    // 13th direct tool + 9 search-only tools: 12 direct + detached_tool; search caps at 8 and never calls live list().
    let mut many = twelve;
    many.push(make("alpha", "alpha", Exposure::Direct, "t13_write", false));
    for i in 1..=9 {
        many.push(make(
            "sentry",
            "sn",
            Exposure::Search,
            &format!("issue_{i}"),
            true,
        ));
    }
    let host = Arc::new(MockPlugins {
        tools: many,
        live_lists: AtomicUsize::new(0),
        called: Mutex::new(vec![]),
    });
    let srv = server_with(Role::Chat, Some(host.clone()), |_| Ok(Value::Null));
    let listed = srv(json!({"id": 1, "method": "tools/list"}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 2 + 12 + 1);
    assert!(names.contains(&"alpha__t12"));
    assert!(!names.contains(&"alpha__t13_write"));
    assert!(!names.contains(&"sn__issue_1"));
    assert!(names.contains(&TOOL));
    assert_eq!(host.live_lists.load(Ordering::SeqCst), 0);

    let search_13 = call(&srv, TOOL, json!({"op": "search", "query": "t13_write"}));
    assert_eq!(search_13["isError"], false);
    assert_eq!(
        host.live_lists.load(Ordering::SeqCst),
        0,
        "tools/list and search must read cached tools without live list()"
    );
    let found: Value =
        serde_json::from_str(search_13["content"][0]["text"].as_str().unwrap()).unwrap();
    let found_tools = found["tools"].as_array().unwrap();
    assert_eq!(found_tools.len(), 1);
    assert_eq!(found_tools[0]["name"], "alpha__t13_write");
    assert_eq!(found_tools[0]["readOnly"], false);
    assert_eq!(
        found_tools[0]["inputSchema"]["properties"]["id"]["type"],
        "string"
    );

    let search_sentry = call(
        &srv,
        TOOL,
        json!({"op": "search", "query": "issue", "plugin": "sentry"}),
    );
    let found_sentry: Value =
        serde_json::from_str(search_sentry["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(found_sentry["total"], 9);
    assert_eq!(found_sentry["tools"].as_array().unwrap().len(), 8);

    let ran = call(
        &srv,
        TOOL,
        json!({"op": "call", "tool": "alpha__t13_write", "arguments": {"id": "42"}}),
    );
    assert_eq!(ran["isError"], false);
    assert_eq!(
        host.called.lock().unwrap().as_slice(),
        &[(
            "alpha".to_string(),
            "t13_write".to_string(),
            json!({"id": "42"})
        )]
    );
}

#[test]
fn work_accepts_optional_plugins() {
    let work: Act = serde_json::from_value(json!({
        "action": "work",
        "args": {"brief": "Do it", "plugins": ["outline", "sentry"]}
    }))
    .unwrap();
    let Act::Work(w) = work else { panic!() };
    assert_eq!(w.plugins, Some(vec!["outline".into(), "sentry".into()]));

    let listed = tools(Role::Session);
    let act = &listed["tools"][1]["inputSchema"]["properties"];
    let names = act["action"]["enum"].as_array().unwrap();
    let i = names.iter().position(|n| n == "work").unwrap();
    assert!(
        act["args"]["anyOf"][i]["properties"]
            .get("plugins")
            .is_some()
    );
}

/// Calls of an old conversation, and what the chats of an older host show.
#[test]
fn plans_and_briefs_are_offered_to_nobody_and_still_read() {
    let old = [
        json!({"action": "loop", "args": {"repo": "/stage", "branch": "feat/x", "steps": []}}),
        json!({"action": "resume_loop", "args": {"plan": "p1"}}),
        json!({"action": "stop_loop", "args": {"plan": "p1"}}),
        json!({"action": "mission", "args": {"brief": {"goal": "Ship"}}}),
    ];
    for act in &old {
        let read: Act = serde_json::from_value(act.clone()).unwrap();
        assert!(matches!(read, Act::Gone(args) if args == act["args"]));
    }
    for role in [
        Role::Chat,
        Role::Session,
        Role::Mission,
        Role::Worker,
        Role::Step,
    ] {
        let listed = tools(role).to_string();
        for word in ["loop", "\"mission\"", "requestId", "brief to approve"] {
            assert!(!listed.contains(word), "{role:?} hears of {word}");
        }
    }
    for name in crate::playbooks::BUILTIN_NAMES {
        let text = crate::playbooks::load(name, None).unwrap();
        assert!(!text.contains("loop"), "{name} tells of the old plans");
    }
    let work = json!({"action": "work", "args": {"brief": "Do it", "requestId": "r1"}});
    assert!(serde_json::from_value::<Act>(work).is_ok());
}

#[test]
fn step_role_exposes_scoped_plugin_tools_and_keeps_step_restrictions() {
    use crate::plugins::Exposure;
    use crate::plugins::mcp::ToolInfo;

    struct StepPlugins(Vec<PluginTool>);

    impl PluginHost for StepPlugins {
        fn list(&self) -> Vec<PluginTool> {
            self.0.clone()
        }

        fn call(&self, prefix: &str, tool: &str, arguments: Value) -> Result<Value, String> {
            Ok(json!({
                "content": [{"type": "text", "text": format!("{prefix}:{tool}:{arguments}")}],
                "isError": false,
            }))
        }
    }

    let plugin_tool = |plugin: &str, exposure: Exposure, name: &str| PluginTool {
        plugin: plugin.into(),
        prefix: plugin.into(),
        exposure,
        tool: ToolInfo {
            name: name.into(),
            description: format!("Run {name}"),
            input_schema: json!({"type": "object"}),
            read_only: true,
            always_confirm: false,
        },
    };
    let host = Arc::new(StepPlugins(vec![
        plugin_tool("alpha", Exposure::Direct, "read_item"),
        plugin_tool("docs", Exposure::Search, "lookup"),
    ]));
    let srv = server_with(Role::Step, Some(host), |call| match call {
        Call::Act(Act::ReportStep(r)) => Ok(json!({"sha": r.sha})),
        _ => Err("unexpected".into()),
    });

    let listed = srv(json!({"id": 1, "method": "tools/list"}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [ACT, "alpha__read_item", TOOL]);

    let direct = call(&srv, "alpha__read_item", json!({"id": "1"}));
    assert_eq!(direct["isError"], false);
    assert_eq!(
        direct["content"][0]["text"],
        r#"alpha:read_item:{"id":"1"}"#
    );

    let broker_call = call(
        &srv,
        TOOL,
        json!({"op": "call", "tool": "docs__lookup", "arguments": {"q": "x"}}),
    );
    assert_eq!(broker_call["isError"], false);
    assert_eq!(
        broker_call["content"][0]["text"],
        r#"docs:lookup:{"q":"x"}"#
    );

    let blocked_read = call(&srv, READ, json!({"query": "{ version }"}));
    assert_eq!(blocked_read["isError"], true);
    let blocked_act = call(
        &srv,
        ACT,
        json!({"action": "work", "args": {"brief": "nope"}}),
    );
    assert_eq!(blocked_act["isError"], true);
    assert!(
        blocked_act["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("proc, report_step or ask_lead")
    );

    let step_ok = call(
        &srv,
        ACT,
        json!({"action": "report_step", "args": {"sha": "abc123", "summary": "done"}}),
    );
    assert_eq!(step_ok["isError"], false);
}

#[test]
fn tools_list_returns_cached_at_once_notifies_on_warm_and_streams_over_http_sse() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;
    use std::time::Duration;

    use crate::plugins::Exposure;
    use crate::plugins::mcp::ToolInfo;

    struct DeferredPlugins {
        cached: Mutex<Vec<PluginTool>>,
        warm_cb: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    }

    impl PluginHost for DeferredPlugins {
        fn list(&self) -> Vec<PluginTool> {
            panic!("tools/list must not call synchronous list()");
        }

        fn list_cached(&self) -> Vec<PluginTool> {
            self.cached.lock().unwrap().clone()
        }

        fn warm(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
            *self.warm_cb.lock().unwrap() = Some(on_change);
        }

        fn call(&self, _prefix: &str, _tool: &str, _args: Value) -> Result<Value, String> {
            Ok(json!({"content": [], "isError": false}))
        }
    }

    let plugins = Arc::new(DeferredPlugins {
        cached: Mutex::new(vec![]),
        warm_cb: Mutex::new(None),
    });
    let srv = server_with(Role::Chat, Some(plugins.clone()), |_| Ok(Value::Null));

    let init =
        srv(json!({"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}));
    assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], true);

    let (tx, rx) = mpsc::channel();
    let _sub = subscribe(&srv, move |note| {
        let _ = tx.send(note);
    })
    .expect("subscription registered");

    let route = http::Route::new(srv.clone(), || {}).unwrap();
    let rest = route.url.trim_start_matches("http://");
    let (host_addr, path) = rest.split_at(rest.find('/').unwrap());
    let sid = init_http_session(host_addr, path);

    // Open a GET SSE stream on the bound session.
    let mut sse_conn = TcpStream::connect(host_addr).unwrap();
    sse_conn
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        sse_conn,
        "GET {path} HTTP/1.1\r\nHost: {host_addr}\r\nAccept: text/event-stream\r\nMcp-Session-Id: {sid}\r\n\r\n"
    )
    .unwrap();
    let mut sse_r = BufReader::new(sse_conn);
    let mut status = String::new();
    sse_r.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    let mut saw_close = false;
    loop {
        let mut line = String::new();
        sse_r.read_line(&mut line).unwrap();
        if line.eq_ignore_ascii_case("connection: close\r\n") {
            saw_close = true;
        }
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    assert!(saw_close, "SSE response must send Connection: close");

    // First tools/list answers immediately with built-in tools and schedules warm.
    let first = srv(json!({"id": 2, "method": "tools/list"}));
    let first_names: Vec<&str> = first["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(first_names, [READ, ACT]);

    // Warm finishes: populates cache and emits notifications/tools/list_changed.
    plugins.cached.lock().unwrap().push(PluginTool {
        plugin: "outline".into(),
        prefix: "outline".into(),
        exposure: Exposure::Direct,
        tool: ToolInfo {
            name: "search".into(),
            description: "Search docs".into(),
            input_schema: json!({"type": "object"}),
            read_only: true,
            always_confirm: false,
        },
    });
    let cb = plugins.warm_cb.lock().unwrap().take().expect("warm called");
    cb();

    let note = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(note["method"], "notifications/tools/list_changed");

    // HTTP SSE stream receives the same notification frame.
    let mut ev = String::new();
    let mut data = String::new();
    sse_r.read_line(&mut ev).unwrap();
    sse_r.read_line(&mut data).unwrap();
    assert_eq!(ev.trim(), "event: message");
    let sse_note: Value =
        serde_json::from_str(data.trim().strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(sse_note["method"], "notifications/tools/list_changed");

    // Next tools/list includes the warmed plugin tool.
    let second = srv(json!({"id": 3, "method": "tools/list"}));
    let second_names: Vec<&str> = second["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(second_names, [READ, ACT, "outline__search"]);
}

fn init_http_session(host_addr: &str, path: &str) -> String {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;

    let mut conn = TcpStream::connect(host_addr).unwrap();
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"},
    })
    .to_string();
    write!(
        conn,
        "POST {path} HTTP/1.1\r\nHost: {host_addr}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut r = BufReader::new(conn);
    let mut sid = None;
    let mut content_len = 0usize;
    loop {
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.trim_end().split_once(':') {
            if k.eq_ignore_ascii_case("mcp-session-id") {
                sid = Some(v.trim().to_owned());
            } else if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap();
            }
        }
    }
    let mut discard = vec![0u8; content_len];
    std::io::Read::read_exact(&mut r, &mut discard).unwrap();
    sid.expect("Mcp-Session-Id")
}

#[test]
fn http_sse_delivers_list_changed_buffered_before_get() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    struct DeferredPlugins {
        warm_cb: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
    }

    impl PluginHost for DeferredPlugins {
        fn list(&self) -> Vec<PluginTool> {
            vec![]
        }

        fn list_cached(&self) -> Vec<PluginTool> {
            vec![]
        }

        fn warm(&self, on_change: Arc<dyn Fn() + Send + Sync>) {
            *self.warm_cb.lock().unwrap() = Some(on_change);
        }

        fn call(&self, _prefix: &str, _tool: &str, _args: Value) -> Result<Value, String> {
            Ok(json!({"content": [], "isError": false}))
        }
    }

    let plugins = Arc::new(DeferredPlugins {
        warm_cb: Mutex::new(None),
    });
    let srv = server_with(Role::Chat, Some(plugins.clone()), |_| Ok(Value::Null));
    let route = http::Route::new(srv.clone(), || {}).unwrap();
    let rest = route.url.trim_start_matches("http://");
    let (host_addr, path) = rest.split_at(rest.find('/').unwrap());
    let sid = init_http_session(host_addr, path);

    // Emit notifications/tools/list_changed BEFORE any GET SSE stream connects.
    let _ = srv(json!({"id": 2, "method": "tools/list"}));
    let cb = plugins.warm_cb.lock().unwrap().take().expect("warm called");
    cb();

    let mut sse_conn = TcpStream::connect(host_addr).unwrap();
    sse_conn
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        sse_conn,
        "GET {path} HTTP/1.1\r\nHost: {host_addr}\r\nAccept: text/event-stream\r\nMcp-Session-Id: {sid}\r\n\r\n"
    )
    .unwrap();
    let mut sse_r = BufReader::new(sse_conn);
    let mut status = String::new();
    sse_r.read_line(&mut status).unwrap();
    assert!(status.starts_with("HTTP/1.1 200"), "{status}");
    loop {
        let mut line = String::new();
        sse_r.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
    }
    let mut ev = String::new();
    let mut data = String::new();
    sse_r.read_line(&mut ev).unwrap();
    sse_r.read_line(&mut data).unwrap();
    assert_eq!(ev.trim(), "event: message");
    let note: Value = serde_json::from_str(data.trim().strip_prefix("data: ").unwrap()).unwrap();
    assert_eq!(note["method"], "notifications/tools/list_changed");
}

#[test]
fn unknown_fields_are_refused_by_name_on_every_act() {
    let cases = [
        (
            "report_finding",
            "endLine",
            json!({"severity": "major", "class": "correctness", "title": "t", "body": "b", "file": "a.rs", "line": 1, "quote": "q", "lenses": [], "endLine": 5}),
        ),
        (
            "report_verdict",
            "sameAs",
            json!({"finding": "f1", "verdict": "confirmed", "quote": "q", "sameAs": "f0"}),
        ),
        (
            "report_group",
            "group",
            json!({"ids": ["f1"], "group": "g"}),
        ),
        (
            "report_outcome",
            "extra",
            json!({"recommend": "accept", "accept": "a", "decline": "d", "defer": "f", "ask_author": "q", "split": "s", "duplicate": "n", "extra": 1}),
        ),
        (
            "report_synthesis",
            "summary",
            json!({"recommendation": "r", "why": "w", "summary": "s"}),
        ),
        (
            "report_idea",
            "summary",
            json!({"title": "t", "body": "b", "summary": "s"}),
        ),
        (
            "report_rank",
            "score",
            json!({"idea": "i", "value": 3, "cost": 2, "reason": "r", "score": 5}),
        ),
        (
            "done",
            "summary",
            json!({"nothing_found": true, "summary": "ok"}),
        ),
        (
            "proc",
            "process",
            json!({"op": "start", "name": "dev", "process": "dev"}),
        ),
        (
            "send",
            "replyTo",
            json!({"to": "a", "text": "hi", "replyTo": "1"}),
        ),
        ("watch", "name", json!({"name": "dev"})),
        (
            "council",
            "model",
            json!({"mode": "review", "over": {"mr": 7}, "model": "opus"}),
        ),
        ("assemble", "base", json!({"repos": [], "base": "main"})),
        (
            "assemble",
            "base_branch",
            json!({"repos": [{"repo": "/a", "base_branch": "main"}]}),
        ),
    ];
    for (action, bad, args) in cases {
        let err = serde_json::from_value::<Act>(json!({"action": action, "args": args}))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(bad),
            "{action} refused without naming {bad}: {err}"
        );
    }
    let council = json!({"action": "council", "args": {
        "mode": "review",
        "over": {"mr": 7},
        "agent": {"provider": "claude", "model": "opus"},
        "agents": {"verifier": {"model": "sonnet"}},
    }});
    assert!(serde_json::from_value::<Act>(council).is_ok());
}

#[test]
fn forge_lifecycle_ops_and_watch_stop_are_advertised_and_parsed() {
    let listed = tools(Role::Chat);
    let act = &listed["tools"][1]["inputSchema"]["properties"];
    let names = act["action"]["enum"].as_array().unwrap();
    let schema = |name: &str| {
        let i = names.iter().position(|n| n == name).unwrap();
        &act["args"]["anyOf"][i]
    };
    let forge_ops = schema("forge")["properties"]["op"]["enum"]
        .as_array()
        .unwrap();
    for op in ["set_draft", "close_mr", "reopen_mr"] {
        assert!(forge_ops.contains(&json!(op)), "forge missing {op}");
    }
    assert!(schema("watch")["properties"].get("stop").is_some());

    for valid in [
        json!({"action": "forge", "args": {"op": "set_draft", "mr": 1, "draft": false}}),
        json!({"action": "forge", "args": {"op": "close_mr", "mr": 1}}),
        json!({"action": "forge", "args": {"op": "reopen_mr", "mr": 1}}),
        json!({"action": "watch", "args": {"stop": "42"}}),
    ] {
        assert!(
            serde_json::from_value::<Act>(valid.clone()).is_ok(),
            "{valid}"
        );
    }
}

#[test]
fn verdict_same_as_names_id_as_the_brief_does() {
    let listed = tools(Role::Participant);
    let act = &listed["tools"][1]["inputSchema"]["properties"];
    let names = act["action"]["enum"].as_array().unwrap();
    let i = names.iter().position(|n| n == "report_verdict").unwrap();
    let desc = act["args"]["anyOf"][i]["properties"]["same_as"]["description"]
        .as_str()
        .unwrap();
    assert!(desc.contains("`id`"), "{desc}");
    assert!(!desc.contains("`ref`"), "{desc}");
}
