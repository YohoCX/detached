use super::*;
use crate::council::marks::Trust;
use crate::council::mode::{Seat, parse_mode};
use crate::council::record::{Event, Started, Subject};
use crate::git::testutil::Sandbox;
use crate::host::{Class, Finding, Severity, Synthesis};

fn builtin_dialectic() -> Mode {
    parse_mode("dialectic", include_str!("../builtin/dialectic.md")).unwrap()
}

#[test]
fn seats_up_to_three_enabled_providers_and_never_two_opus() {
    let all = AdapterConfig {
        claude: true,
        codex: true,
        antigravity: true,
        ..AdapterConfig::default()
    };
    let mut m = builtin_dialectic();
    seat_mode(&mut m, &all);
    let seated: Vec<(&str, String)> = m
        .roster
        .iter()
        .map(|s| (s.role.as_str(), s.model()))
        .collect();
    assert_eq!(
        seated,
        [
            ("thesis", "opus".into()),
            ("antithesis", "codex".into()),
            ("challenger", "antigravity".into()),
        ]
    );
    let two = AdapterConfig {
        claude: true,
        codex: true,
        antigravity: false,
        ..AdapterConfig::default()
    };
    let mut m = builtin_dialectic();
    seat_mode(&mut m, &two);
    let seated: Vec<(&str, String)> = m
        .roster
        .iter()
        .map(|s| (s.role.as_str(), s.model()))
        .collect();
    assert_eq!(
        seated,
        [("thesis", "opus".into()), ("antithesis", "codex".into())]
    );
    let claude_only = AdapterConfig::default();
    let mut m = builtin_dialectic();
    seat_mode(&mut m, &claude_only);
    let seated: Vec<(&str, String)> = m
        .roster
        .iter()
        .map(|s| (s.role.as_str(), s.model()))
        .collect();
    assert_eq!(
        seated,
        [("thesis", "opus".into()), ("antithesis", "sonnet".into())]
    );
    let codex_only = AdapterConfig {
        claude: false,
        codex: true,
        antigravity: false,
        ..AdapterConfig::default()
    };
    let mut m = builtin_dialectic();
    seat_mode(&mut m, &codex_only);
    let seated: Vec<(&str, String)> = m
        .roster
        .iter()
        .map(|s| (s.role.as_str(), s.model()))
        .collect();
    assert_eq!(
        seated,
        [("thesis", "codex".into()), ("antithesis", "codex".into())]
    );
    assert_eq!(m.synthesizer.as_deref(), Some("codex"));
}

#[test]
fn rebuttal_round_stop_and_position_change_evidence_rule() {
    assert_eq!(validate_rebuttal("  "), Some("a rebuttal"));
    assert_eq!(
        validate_rebuttal("POSITION: changed\nI agree now."),
        Some("citing the argument or evidence for its changed position")
    );
    assert_eq!(
        validate_rebuttal("POSITION: changed\nEVIDENCE: none"),
        Some("citing the argument or evidence for its changed position")
    );
    assert_eq!(
        validate_rebuttal("POSITION: changed\nEVIDENCE: cargo test foo failed at a.rs:10"),
        None
    );
    assert_eq!(validate_rebuttal("POSITION: unchanged\nStill holds."), None);
    assert_eq!(
        validate_rebuttal("POSITION: changed.\nNo evidence."),
        Some("citing the argument or evidence for its changed position")
    );
    assert_eq!(
        validate_rebuttal("POSITION: changed!\nEVIDENCE: test failed"),
        None
    );

    let obj = "POSITION: unchanged\nOBJECTION: race in cache";
    let no_obj = "POSITION: unchanged\nOBJECTION: none";
    let agree = "POSITION: agree\nOBJECTION: minor";
    let agree_dot = "POSITION: agree.\nOBJECTION: minor";
    assert!(should_continue_rebut(1, &[obj, no_obj]));
    assert!(!should_continue_rebut(1, &[no_obj, no_obj]));
    assert!(!should_continue_rebut(1, &[agree, agree]));
    assert!(!should_continue_rebut(1, &[agree_dot, agree_dot]));
    assert!(!should_continue_rebut(2, &[obj, obj]));
}

#[test]
fn mind_changes_and_rebuttals_exclude_agree_and_degraded_entries() {
    let mut s = State::default();
    for (at, name, note, degraded) in [
        (
            1,
            "rebut-thesis",
            "POSITION: agree\nEVIDENCE: a.rs:1 confirms my draft",
            false,
        ),
        (
            2,
            "rebut-antithesis",
            "POSITION: changed\nEVIDENCE: bench proved it",
            true,
        ),
        (
            3,
            "rebut-challenger",
            "POSITION: changed\nEVIDENCE: test at b.rs:4 failed",
            false,
        ),
    ] {
        s.apply(
            at,
            &Event::ParticipantStarted {
                participant: name.into(),
                role: name.into(),
                lenses: vec![],
                stage: Stage::Rebut,
                model: "opus".into(),
                effort: "high".into(),
                actual: None,
                attempt: 1,
                session: None,
            },
        );
        s.apply(
            at + 10,
            &Event::Reported {
                participant: name.into(),
                nothing_found: false,
                note: Some(note.into()),
            },
        );
        if degraded {
            s.apply(
                at + 20,
                &Event::Degraded {
                    participant: name.into(),
                    cause: "rejected".into(),
                },
            );
        }
    }
    assert_eq!(
        mind_changes(&s),
        vec![MindChange {
            who: "challenger".into(),
            why: "test at b.rs:4 failed".into(),
        }]
    );
    let rebuts = rebuttals(&s);
    let rebut_by: Vec<&str> = rebuts.iter().map(|(by, _)| by.as_str()).collect();
    assert_eq!(rebut_by, ["thesis", "challenger"]);
}

fn preview_with(accepted: bool, refused_providers: BTreeMap<String, String>) -> Preview {
    Preview {
        subject: Subject {
            repo: String::new(),
            branch: "main".into(),
            remote: false,
            base: "main".into(),
            base_sha: String::new(),
            head_sha: String::new(),
            of: Default::default(),
        },
        trust: Trust {
            trusted: false,
            why: String::new(),
        },
        authors: vec![],
        items: vec![],
        accepted,
        fingerprint: String::new(),
        refused: refused_providers.get(CODEX.id).cloned(),
        refused_providers,
        seats: vec![],
        limits: vec![],
        fault: None,
    }
}

#[test]
fn configure_mode_enforces_per_provider_trust_and_safe_debate_seating_and_scout() {
    // Unaccepted tree with Claude disabled: scout must be haiku, debate seats opus + sonnet.
    let sb = Sandbox::new();
    let exe = sb.dir.path().join("cli");
    std::fs::write(&exe, "").unwrap();
    sb.state
        .set_block(
            adapters::BLOCK,
            AdapterConfig {
                claude: false,
                codex: true,
                antigravity: true,
                ..AdapterConfig::default()
            },
        )
        .unwrap();
    let mut mode = builtin_dialectic();
    let mut limits = vec![];
    let scout = configure_mode(
        &sb.state,
        &mut mode,
        &Start::default(),
        &preview_with(false, BTreeMap::new()),
        &mut limits,
    )
    .unwrap();
    assert_eq!(scout, "haiku");
    let seated: Vec<String> = mode.roster.iter().map(Seat::model).collect();
    assert_eq!(seated, ["opus", "sonnet"]);
    assert_eq!(mode.synthesizer.as_deref(), Some("sonnet"));
    assert_eq!(limits.len(), 1);
    assert!(
        limits[0].contains("Codex and Antigravity do not run"),
        "{limits:?}"
    );

    // Unaccepted tree with 3 providers enabled: debate seats opus + sonnet (max 2, never 3 opus).
    sb.state
        .set_block(
            adapters::BLOCK,
            AdapterConfig {
                cli: [CODEX.id, ANTIGRAVITY.id]
                    .map(|id| (id.into(), exe.display().to_string()))
                    .into(),
                claude: true,
                codex: true,
                antigravity: true,
                ..AdapterConfig::default()
            },
        )
        .unwrap();
    let mut mode = builtin_dialectic();
    let mut limits = vec![];
    let scout = configure_mode(
        &sb.state,
        &mut mode,
        &Start::default(),
        &preview_with(false, BTreeMap::new()),
        &mut limits,
    )
    .unwrap();
    assert_eq!(scout, "haiku");
    let seated: Vec<String> = mode.roster.iter().map(Seat::model).collect();
    assert_eq!(seated, ["opus", "sonnet"]);

    // Accepted tree with .agent/ refusal only: review with Codex keeps Codex and adds no limit.
    let agy_refused = BTreeMap::from([(
        ANTIGRAVITY.id.into(),
        ".agent/link is a link: the scan refuses it".into(),
    )]);
    let mut review = parse_mode("review", include_str!("../builtin/review.md")).unwrap();
    let mut limits = vec![];
    let start_codex = Start {
        codex: true,
        ..Start::default()
    };
    configure_mode(
        &sb.state,
        &mut review,
        &start_codex,
        &preview_with(true, agy_refused.clone()),
        &mut limits,
    )
    .unwrap();
    assert_eq!(review.verifiers[0], CODEX.id);
    assert!(limits.is_empty(), "{limits:?}");

    // Same .agent/ refusal on 3-provider dialectic drops only Antigravity and keeps Claude + Codex.
    let mut mode = builtin_dialectic();
    let mut limits = vec![];
    configure_mode(
        &sb.state,
        &mut mode,
        &Start::default(),
        &preview_with(true, agy_refused),
        &mut limits,
    )
    .unwrap();
    let seated: Vec<String> = mode.roster.iter().map(Seat::model).collect();
    assert_eq!(seated, ["opus", "codex"]);
    assert_eq!(limits.len(), 1);
    assert!(
        limits[0].contains("Antigravity does not run") && !limits[0].contains("Codex"),
        "{limits:?}"
    );
}

#[test]
fn an_enabled_provider_without_its_cli_leaves_the_debate_to_claude() {
    let sb = Sandbox::new();
    sb.state
        .set_block(
            adapters::BLOCK,
            AdapterConfig {
                cli: [(CODEX.id.into(), "/nowhere/codex".into())].into(),
                codex: true,
                ..AdapterConfig::default()
            },
        )
        .unwrap();
    let mut mode = builtin_dialectic();
    let mut limits = vec![];
    configure_mode(
        &sb.state,
        &mut mode,
        &Start::default(),
        &preview_with(true, BTreeMap::new()),
        &mut limits,
    )
    .unwrap();
    let seated: Vec<String> = mode.roster.iter().map(Seat::model).collect();
    assert_eq!(seated, ["opus", "sonnet"]);
    assert!(
        limits[0] == "Codex does not run here: no CLI was found",
        "{limits:?}"
    );
}

#[test]
fn scout_questions_normalize_dedup_and_cap_tokens() {
    let note = "Case text.\nSCOUT: Where is auth checked?\n- scout: none\nSCOUT: Check retries";
    assert_eq!(
        extract_scouts(note),
        vec!["Where is auth checked?", "Check retries"]
    );
    assert_eq!(
        normalize_question("  Where   is auth checked? "),
        normalize_question("where is auth checked")
    );
    assert_eq!(
        cap_tokens("src/a.rs:4 short fact", 400),
        "src/a.rs:4 short fact"
    );
    let long = std::iter::repeat_n("fact", 500)
        .collect::<Vec<_>>()
        .join(" ");
    let capped = cap_tokens(&long, SCOUT_MAX_TOKENS);
    assert!(capped.ends_with('…'));
    assert!(capped.split_whitespace().count() <= SCOUT_MAX_TOKENS);
    assert!(capped.chars().count() <= SCOUT_MAX_TOKENS * 4 + 1);
}

#[test]
fn summarize_merges_judge_directives_mind_changes_and_unresolved_objections() {
    let mut s = State::default();
    s.apply(
        1,
        &Event::ParticipantStarted {
            participant: "rebut-antithesis".into(),
            role: "antithesis".into(),
            lenses: vec![],
            stage: Stage::Rebut,
            model: "codex".into(),
            effort: "high".into(),
            actual: None,
            attempt: 1,
            session: None,
        },
    );
    s.apply(
        2,
        &Event::Reported {
            participant: "rebut-antithesis".into(),
            nothing_found: false,
            note: Some(
                "POSITION: changed\nEVIDENCE: bench showed 4x faster reads\nOBJECTION: none".into(),
            ),
        },
    );
    s.apply(
        3,
        &Event::Synthesis {
            participant: "synthesize".into(),
            synthesis: Synthesis {
                recommendation: "Use memory cache".into(),
                why: "Throughput wins.\nOPEN_DISAGREEMENT: Eviction limit left to owner".into(),
            },
        },
    );
    let view = summarize(&s);
    assert_eq!(view.why, "Throughput wins.");
    assert_eq!(
        view.changed_mind,
        vec![MindChange {
            who: "antithesis".into(),
            why: "bench showed 4x faster reads".into(),
        }]
    );
    assert_eq!(
        view.open_disagreements,
        vec!["Eviction limit left to owner".to_string()]
    );
}

#[test]
fn compare_debates_matches_single_self_check_on_same_subject() {
    let sha = "a".repeat(40);
    let make_started = |mode: &str, seats: Vec<Seat>| {
        Event::RunStarted(Box::new(Started {
            subject: Subject {
                repo: "/r".into(),
                branch: "main".into(),
                remote: false,
                base: "main".into(),
                base_sha: sha.clone(),
                head_sha: sha.clone(),
                of: Default::default(),
            },
            mode: mode.into(),
            trusted: true,
            seats,
            prompts: Default::default(),
            cli: None,
            schema: 1,
            limits: vec![],
            priors: vec![],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        }))
    };
    let finding = |file: &str, line: u32, title: &str| Finding {
        severity: Severity::Major,
        class: Class::Correctness,
        title: title.into(),
        body: "b".into(),
        fix: None,
        file: file.into(),
        line,
        end_line: None,
        quote: "q".into(),
        lenses: vec![],
    };
    let seat = |role: &str| Seat {
        role: role.into(),
        model: "opus".into(),
        provider: "claude".into(),
        effort: "high".into(),
    };

    let mut debate = State::default();
    debate.apply(
        10,
        &make_started("dialectic", vec![seat("thesis"), seat("antithesis")]),
    );
    debate.apply(
        11,
        &Event::ParticipantStarted {
            participant: "thesis".into(),
            role: "thesis".into(),
            lenses: vec![],
            stage: Stage::Find,
            model: "opus".into(),
            effort: "high".into(),
            actual: None,
            attempt: 1,
            session: None,
        },
    );
    debate.apply(
        12,
        &Event::Usage {
            participant: "thesis".into(),
            tokens: 300_000,
            cost: None,
        },
    );
    debate.apply(
        13,
        &Event::Finding {
            participant: "thesis".into(),
            id: "t-1".into(),
            finding: finding("a.rs", 10, "shared bug"),
            unverified: None,
        },
    );
    debate.apply(
        14,
        &Event::Finding {
            participant: "thesis".into(),
            id: "t-2".into(),
            finding: finding("b.rs", 20, "debate only"),
            unverified: None,
        },
    );

    let mut single = State::default();
    single.apply(20, &make_started("self-check", vec![seat("facts")]));
    single.apply(
        21,
        &Event::ParticipantStarted {
            participant: "facts".into(),
            role: "facts".into(),
            lenses: vec![],
            stage: Stage::Find,
            model: "opus".into(),
            effort: "high".into(),
            actual: None,
            attempt: 1,
            session: None,
        },
    );
    single.apply(
        22,
        &Event::Usage {
            participant: "facts".into(),
            tokens: 100_000,
            cost: None,
        },
    );
    single.apply(
        23,
        &Event::Finding {
            participant: "facts".into(),
            id: "b-1".into(),
            finding: finding("a.rs", 11, "shared bug near line"),
            unverified: None,
        },
    );
    single.apply(
        24,
        &Event::Finding {
            participant: "facts".into(),
            id: "b-2".into(),
            finding: finding("c.rs", 5, "single only"),
            unverified: None,
        },
    );

    let mut records = BTreeMap::new();
    records.insert(("question_cache".into(), "r1-debate".into()), debate);
    records.insert(("question_cache".into(), "r2-single".into()), single);
    let cmp = compare_debates(&records);
    assert_eq!(cmp.len(), 1);
    assert_eq!(
        (
            cmp[0].debate_findings,
            cmp[0].single_findings,
            cmp[0].shared,
            cmp[0].debate_only,
            cmp[0].single_only,
            cmp[0].debate_tokens,
            cmp[0].single_tokens,
        ),
        (2, 2, 1, 1, 1, 300_000, 100_000)
    );
}

#[test]
fn start_of_accepts_dialectic_and_self_check_on_same_question_task() {
    use crate::council::run::{start_of, task_of};
    use crate::host::{CouncilAct, CouncilOver};

    let sb = Sandbox::new();
    let repo = sb.path("r");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.git(&repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
    let at = repo.display().to_string();
    let act = |mode: &str| CouncilAct {
        mode: mode.into(),
        over: CouncilOver::Question("Cache in memory?".into()),
        repo: None,
        intent: Some("choose cache".into()),
        focus: Some("memory".into()),
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    };
    let d = start_of(&sb.state, &act("dialectic"), &at).unwrap();
    let s = start_of(&sb.state, &act("self-check"), &at).unwrap();
    assert_eq!(task_of(&d), task_of(&s));
}
