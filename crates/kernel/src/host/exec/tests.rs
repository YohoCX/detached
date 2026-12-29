use std::sync::Arc;

use super::validate::objects;
use super::*;

fn snap() -> Snap {
    let file = |path: &str, index, worktree| FileChange {
        path: path.into(),
        orig_path: None,
        index,
        worktree,
        conflicted: false,
    };
    let status = RepoStatus {
        branch: Some("main".into()),
        head: None,
        upstream: None,
        upstream_gone: false,
        ahead: 1,
        behind: 0,
        changes: vec![file("a.rs", 'M', '.'), file("new", '?', '?')],
        last_commit: None,
        in_progress: None,
    };
    let info = RepoInfo {
        path: "/w/app".into(),
        name: "app".into(),
        folder: "/w".into(),
        worktree_of: None,
        read_only: false,
        held: false,
    };
    Snap {
        repos: vec![RepoSnap {
            info,
            status: Some(Ok(status)),
            mrs: vec![],
            skills: None,
            docs: None,
            processes: None,
        }],
        current: Some("/w/app".into()),
        ..Snap::default()
    }
}

fn refused(query: &str) -> String {
    run(&snap(), query)
        .err()
        .unwrap_or_else(|| panic!("{query} ran"))
}

fn inline_graphql(text: &str) -> Vec<&str> {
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
                let span = line[i + 1..i + 1 + end].trim();
                if span.starts_with('{') && span.ends_with('}') && !span.starts_with("{\"") {
                    out.push(span);
                }
                i = i + 1 + end + 1;
            } else {
                i += 1;
            }
        }
    }
    out
}

#[test]
fn the_cookbook_s_queries_pass_the_schema() {
    let mut texts: Vec<(&str, String)> = playbooks::BUILTIN_NAMES
        .iter()
        .map(|&name| (name, playbooks::load(name, None).unwrap()))
        .collect();
    texts.push(("common", playbooks::COMMON.into()));
    texts.push(("step", playbooks::STEP.into()));
    let mut blocks = 0;
    let mut inline = 0;
    for (name, text) in &texts {
        for q in text
            .split("```graphql\n")
            .skip(1)
            .map(|b| b.split("```").next().unwrap())
        {
            blocks += 1;
            run(&Snap::default(), q).unwrap_or_else(|e| panic!("{name}: {q}{e}"));
        }
        for q in inline_graphql(text) {
            inline += 1;
            run(&Snap::default(), q).unwrap_or_else(|e| panic!("{name}: {q}{e}"));
        }
    }
    assert!(blocks > 15);
    assert!(inline >= 3);
}

#[test]
fn a_queue_over_256_kib_fits_in_inbox_pages() {
    let mut snap = Snap::default();
    for i in 0..20 {
        Arc::make_mut(&mut snap.inbox).messages.push(Message {
            id: i.to_string(),
            from: "sender".into(),
            text: "\0".repeat(16 * 1024),
            reply_to: None,
            read: false,
            read_bytes: 0,
            report: false,
            worker: None,
        });
    }
    assert!(run(&snap, "{ inbox { text } }").is_err());
    let mut after = Value::Null;
    for i in (0..20).step_by(2) {
        let (out, _, read) = run(
            &snap,
            &format!("{{ inboxPage(after: {after}) {{ id text cursor }} }}"),
        )
        .unwrap();
        assert!(out.to_string().len() < SIZE);
        let rows = out["data"]["inboxPage"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["id"], i.to_string());
        assert_eq!(rows[1]["id"], (i + 1).to_string());
        assert_eq!(read.len(), 2);
        after = rows[1]["cursor"].clone();
    }
}

#[test]
fn every_sdl_field_has_a_resolver_and_every_resolver_a_field() {
    for o in objects() {
        for f in &o.fields {
            assert!(resolver(o.name, f.name).is_some(), "{}.{}", o.name, f.name);
        }
    }
    for (ty, name, _) in RESOLVERS.iter().chain(rows::RESOLVERS) {
        assert!(field(ty, name).is_some(), "{ty}.{name} is not in the SDL");
    }
}

#[test]
fn a_query_reads_the_snapshot_and_names_what_was_not_loaded() {
    let (out, needs, _) = run(
        &snap(),
        "{ schema workspace { current { name branch ahead status { changed staged \
            files(limit: 1) { path kind } } m: mrs(state: OPENED) { id } } } }",
    )
    .unwrap();
    assert_eq!(out["data"]["schema"], SDL);
    let current = &out["data"]["workspace"]["current"];
    assert_eq!(
        current["status"],
        json!({"changed": 2, "staged": 1, "files": [{"path": "a.rs", "kind": "MODIFIED"}]})
    );
    assert_eq!(
        (&current["branch"], &current["ahead"]),
        (&json!("main"), &json!(1))
    );
    assert_eq!(current["m"], Value::Null);
    assert_eq!(
        out["errors"][0]["path"],
        json!(["workspace", "current", "m"])
    );
    assert_eq!(needs, [Need::Mrs("/w/app".into(), true)]);
}

#[test]
fn what_is_outside_the_subset_or_the_limits_is_refused_by_name() {
    for (query, said) in [
        ("{ ...F } fragment F on Query { schema }", "Fragments"),
        (
            "{ workspace { ... on Workspace { current { name } } } }",
            "Fragments",
        ),
        (
            "query($p: String!) { repo(path: $p) { name } }",
            "Variables",
        ),
        ("{ repo(path: $p) { name } }", "Variables"),
        ("{ schema @include(if: true) }", "Directives"),
        ("{ __schema { types { name } } }", "Introspection"),
        ("subscription { schema }", "Subscriptions"),
        ("mutation { schema }", "Mutations"),
        (
            "{ a { b { c { d { e { f { g { h { i } } } } } } } } }",
            "deeper than 8",
        ),
        ("{ workspace { nope } }", "Workspace has no field `nope`"),
        ("{ repo { name } }", "`repo` needs `path`"),
        (
            "{ workspace { current { mrs(state: OPEN) { id } } } }",
            "`mrs`'s `state`",
        ),
        ("{ workspace }", "needs a selection"),
        ("{ schema { x } }", "takes no selection"),
    ] {
        let e = refused(query);
        assert!(e.contains(said), "{query}: {e}");
    }
    let mut big = snap();
    let Some(Ok(status)) = &mut big.repos[0].status else {
        unreachable!()
    };
    let f = status.changes[0].clone();
    status.changes = (0..4000)
        .map(|i| FileChange {
            path: format!("{i:0>80}"),
            ..f.clone()
        })
        .collect();
    let e = run(
        &big,
        "{ workspace { repos { status { files { path } } } } }",
    )
    .unwrap_err();
    assert!(e.contains("256 KB"), "{e}");
    assert!(
        run(
            &big,
            "{ workspace { repos { status { files(limit: 10) { path } } } } }"
        )
        .is_ok()
    );
}

#[test]
fn aliases_stop_the_build_once_past_the_limit() {
    let mut snap = snap();
    snap.repos[0].status = None;
    let aliases: String = (0..20_000)
        .map(|i| format!("s{i}: status {{ changed }} "))
        .collect();
    let query = format!("{{ workspace {{ repos {{ {aliases} }} }} }}");
    assert!(run(&snap, &query).unwrap_err().contains("256 KB"));
    let doc = parse_query(&query).unwrap();
    let mut shadowed = HashSet::new();
    let set = check(&doc, &mut shadowed).unwrap();
    let c = Ctx {
        snap: &snap,
        disk_councils: &[],
        shadowed,
        needs: RefCell::default(),
        env: OnceCell::new(),
        available: OnceCell::new(),
        limits: OnceCell::new(),
        full_mrs: RefCell::default(),
        errors: RefCell::default(),
        read: RefCell::default(),
        size: Cell::default(),
    };
    object(&c, "Query", Node::Query, set, &mut vec![]);
    assert!(c.needs.borrow().len() < 5000);
}

#[test]
fn skills_query_returns_plugin_skill_body_files_and_file_text() {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join("find-docs");
    std::fs::create_dir_all(skill_dir.join("references")).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\ndescription: Search Outline before asking\n---\nSearch Outline first.",
    )
    .unwrap();
    std::fs::write(skill_dir.join("references/api.md"), "POST /api/search").unwrap();
    let mut snap = snap();
    let (_, needs, _) = run(&snap, r#"{ skills(query: "outline") { name } }"#).unwrap();
    assert_eq!(needs, [Need::SessionSkills]);
    snap.skills = Some(Ok(vec![Skill {
        name: "find-docs".into(),
        source: Source::Plugin,
        repo: None,
        plugin: Some(detached_core::skills::PluginSource {
            id: "outline".into(),
            name: "Outline".into(),
        }),
        path: skill_dir,
        description: Some("Search Outline before asking".into()),
        hash: None,
        trusted: true,
        disabled: false,
        error: None,
        overridden: None,
    }]));
    let (out, needs, _) = run(
        &snap,
        r#"{ skills(query: "outline") { name source plugin description body files guide: file(path: "references/api.md") } }"#,
    )
    .unwrap();
    assert!(needs.is_empty());
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["skills"],
        json!([{
            "name": "find-docs",
            "source": "PLUGIN",
            "plugin": "Outline",
            "description": "Search Outline before asking",
            "body": "---\ndescription: Search Outline before asking\n---\nSearch Outline first.",
            "files": ["SKILL.md", "references/api.md"],
            "guide": "POST /api/search",
        }])
    );
    let (empty, _, _) = run(&snap, r#"{ skills(query: "nonexistent") { name } }"#).unwrap();
    assert_eq!(empty["data"]["skills"], json!([]));
}

#[test]
fn usage_query_returns_period_totals_and_grouped_rows() {
    let sb = detached_core::git::testutil::Sandbox::new();
    let now = detached_core::os::now_ms() as i64;
    let store = detached_core::run_record::Store::open_global(&sb.state).unwrap();
    store
        .save_turn(&detached_core::run_record::TurnRecord {
            id: "u1".into(),
            session: "s1".into(),
            provider: "claude".into(),
            kind: detached_core::run_record::TurnKind::Mission,
            finished_at_ms: now,
            metrics: detached_core::run_record::Metrics {
                model: Some("claude-sonnet-4".into()),
                tokens: Some((400, 100)),
                cache_read: Some(50),
                cache_write: Some(25),
                duration_ms: 1200,
                limit_share: vec![detached_core::run_record::LimitShare {
                    window: "5h".into(),
                    percent: 1.5,
                    resets_at_ms: 10,
                }],
            },
            outcome: detached_core::run_record::TurnOutcome::Stopped(
                detached_core::backend::StopReason::EndTurn,
            ),
            cost: Some(0.03),
            cost_per_turn: true,
            scope: None,
            effort: None,
            mission: None,
        })
        .unwrap();
    store
        .save_turn(&detached_core::run_record::TurnRecord {
            id: "u2".into(),
            session: "s2".into(),
            provider: "codex".into(),
            kind: detached_core::run_record::TurnKind::Worker,
            finished_at_ms: now - 40 * 86_400_000,
            metrics: detached_core::run_record::Metrics {
                model: Some("gpt-5".into()),
                tokens: Some((900, 100)),
                ..Default::default()
            },
            outcome: detached_core::run_record::TurnOutcome::Stopped(
                detached_core::backend::StopReason::EndTurn,
            ),
            cost: None,
            cost_per_turn: true,
            scope: None,
            effort: None,
            mission: None,
        })
        .unwrap();
    let _dir = sb.dir;
    let snap = Snap {
        core: Some(Arc::new(sb.state)),
        ..Snap::default()
    };
    let (out, needs, _) = run(
        &snap,
        "{ usage(period: DAYS_7, groupBy: PROVIDER) { period groupBy totals { turns inputTokens outputTokens cacheReadTokens cacheWriteTokens totalTokens durationMs reportedCostUsd estimatedCostUsd turnsWithoutCost limitShare { window percent } } rows { key label totals { turns totalTokens turnsWithoutCost } } } }",
    )
    .unwrap();
    assert!(needs.is_empty());
    let usage = &out["data"]["usage"];
    assert_eq!(usage["period"], "DAYS_7");
    assert_eq!(usage["groupBy"], "PROVIDER");
    assert_eq!(usage["totals"]["turns"], 1);
    assert_eq!(usage["totals"]["totalTokens"], 575);
    assert_eq!(usage["totals"]["reportedCostUsd"], 0.03);
    assert_eq!(usage["totals"]["estimatedCostUsd"], Value::Null);
    assert_eq!(usage["totals"]["turnsWithoutCost"], 0);
    assert_eq!(
        usage["totals"]["limitShare"],
        json!([{"window": "5h", "percent": 1.5}])
    );
    assert_eq!(usage["rows"][0]["key"], "claude");
    assert_eq!(usage["rows"][0]["label"], "Claude Agent");
    assert_eq!(usage["rows"][0]["totals"]["turnsWithoutCost"], 0);

    let (all, _, _) = run(
        &snap,
        "{ usage(period: ALL, groupBy: KIND) { totals { turns turnsWithoutCost } rows { key label totals { turnsWithoutCost } } } }",
    )
    .unwrap();
    assert_eq!(all["data"]["usage"]["totals"]["turns"], 2);
    assert_eq!(all["data"]["usage"]["totals"]["turnsWithoutCost"], 1);
    assert_eq!(all["data"]["usage"]["rows"].as_array().unwrap().len(), 2);
}

#[test]
fn agents_query_returns_readiness_models_and_remaining_limits() {
    let sb = detached_core::git::testutil::Sandbox::new();
    let now = detached_core::os::now_ms();
    detached_core::limits::record(
        &sb.state,
        "claude",
        None,
        &[
            detached_core::backend::Limit {
                name: "5h".into(),
                used: 31.0,
                resets: Some(now + 3_600_000),
                read_at: now,
                of: vec![],
                disabled: false,
            },
            detached_core::backend::Limit {
                name: "Fable".into(),
                used: 100.0,
                resets: Some(now + 7_200_000),
                read_at: now,
                of: vec!["fable".into()],
                disabled: false,
            },
            detached_core::backend::Limit {
                name: "Expired".into(),
                used: 95.0,
                resets: Some(now.saturating_sub(60_000)),
                read_at: now.saturating_sub(120_000),
                of: vec![],
                disabled: false,
            },
        ],
    )
    .unwrap();
    let query = "{ agents { provider name ready why models { id label efforts } limits { name left resets of } } }";
    let (unloaded, needs, _) = run(&Snap::default(), query).unwrap();
    assert_eq!(unloaded["data"]["agents"], Value::Null);
    assert_eq!(needs, [Need::Agents]);

    let _dir = sb.dir;
    let snap = Snap {
        core: Some(Arc::new(sb.state)),
        agents: Some(vec![
            AgentSnap {
                provider: "claude".into(),
                name: "Claude Agent".into(),
                ready: true,
                why: None,
                models: vec![AgentModelSnap {
                    id: "sonnet".into(),
                    label: "Sonnet".into(),
                    efforts: vec!["medium".into(), "high".into()],
                }],
                limits_supported: true,
            },
            AgentSnap {
                provider: "codex".into(),
                name: "Codex".into(),
                ready: false,
                why: Some("Not logged in".into()),
                models: vec![],
                limits_supported: false,
            },
        ]),
        ..Snap::default()
    };
    let (out, needs, _) = run(&snap, query).unwrap();
    assert!(needs.is_empty());
    assert!(out.get("errors").is_none(), "{out}");
    let rows = out["data"]["agents"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["provider"], "claude");
    assert_eq!(rows[0]["name"], "Claude Agent");
    assert_eq!(rows[0]["ready"], true);
    assert_eq!(rows[0]["why"], Value::Null);
    assert_eq!(
        rows[0]["models"],
        json!([{"id": "sonnet", "label": "Sonnet", "efforts": ["medium", "high"]}])
    );
    let limits = rows[0]["limits"].as_array().unwrap();
    assert_eq!(limits.len(), 2, "{limits:?}");
    assert_eq!(limits[0]["name"], "5h");
    assert_eq!(limits[0]["left"], 69.0);
    let resets = limits[0]["resets"].as_str().unwrap();
    assert!(!resets.is_empty() && !resets.ends_with(" UTC"), "{resets}");
    assert_eq!(limits[0]["of"], json!([]));
    assert_eq!(limits[1]["name"], "Fable");
    assert_eq!(limits[1]["left"], 0.0);
    assert_eq!(limits[1]["of"], json!(["fable"]));

    assert_eq!(rows[1]["provider"], "codex");
    assert_eq!(rows[1]["ready"], false);
    assert_eq!(rows[1]["why"], "Not logged in");
    assert_eq!(rows[1]["limits"], json!([]));
}

#[test]
fn councils_query_exposes_what_the_verifier_said() {
    use detached_core::council::record::{Event, State};
    use detached_core::host::{Class, Finding, Judged, Severity, Verdict};

    let mut state = State::default();
    let finding = |id: &str| Event::Finding {
        participant: "bugs".into(),
        id: id.into(),
        finding: Finding {
            severity: Severity::Major,
            class: Class::Correctness,
            title: format!("Title {id}"),
            body: "Original".into(),
            fix: None,
            file: "src/lib.rs".into(),
            line: 10,
            end_line: None,
            quote: "q".into(),
            lenses: vec![],
        },
        unverified: None,
    };
    state.apply(0, &finding("f1"));
    state.apply(0, &finding("f2"));
    state.apply(
        1,
        &Event::Verdict {
            participant: "v1".into(),
            model: "sonnet".into(),
            verdict: Verdict {
                finding: "f1".into(),
                verdict: Judged::Refined,
                quote: "q".into(),
                body: Some("Only when input is negative".into()),
                same_as: None,
            },
            earlier: vec![],
        },
    );
    state.apply(
        2,
        &Event::Verdict {
            participant: "v2".into(),
            model: "sonnet".into(),
            verdict: Verdict {
                finding: "f2".into(),
                verdict: Judged::Confirmed,
                quote: "q".into(),
                body: None,
                same_as: None,
            },
            earlier: vec![],
        },
    );
    let snap = Snap {
        councils: vec![super::super::council_snap(
            "r1".into(),
            "/w/app".into(),
            "review".into(),
            &state,
            None,
        )],
        ..Snap::default()
    };
    let (out, needs, _) = run(
        &snap,
        "{ councils { run findings { id verdict verifier } } }",
    )
    .unwrap();
    assert!(needs.is_empty());
    assert!(out.get("errors").is_none(), "{out}");
    assert_eq!(
        out["data"]["councils"][0]["findings"],
        json!([
            {"id": "f1", "verdict": "refined", "verifier": "Only when input is negative"},
            {"id": "f2", "verdict": "confirmed", "verifier": null},
        ])
    );
}
