use serde_json::json;

use super::*;
use crate::adapters::ANTIGRAVITY;
use crate::council::mode::parse_mode;
use crate::git::testutil::Sandbox;

fn start(mode: &str, depth: Depth) -> Start {
    Start {
        mode: mode.into(),
        depth,
        ..Start::default()
    }
}

fn all_on() -> AdapterConfig {
    AdapterConfig {
        codex: true,
        antigravity: true,
        ..AdapterConfig::default()
    }
}

fn preset() -> Preset {
    let model = |value: &str, efforts: &[&str]| json!({"value": value, "efforts": efforts});
    serde_json::from_value(json!({"providers": {
        "claude": {"models": [model("opus", &["medium", "high", "max"]),
            model("sonnet", &["medium", "high"]), model("haiku", &[])]},
        "codex": {"models": [model("gpt-5.5", &["medium", "high", "xhigh"])]},
    }}))
    .unwrap()
}

fn who(v: serde_json::Value) -> Choice {
    serde_json::from_value(v).unwrap()
}

fn sit(m: &str, s: &Start, cfg: &AdapterConfig) -> Mode {
    let file = format!("{}/src/council/builtin/{m}.md", env!("CARGO_MANIFEST_DIR"));
    let mut m = parse_mode(m, &std::fs::read_to_string(file).unwrap().replace('\r', "")).unwrap();
    seat(&mut m, s, cfg, &preset());
    m
}

/// Everyone as `name model effort`.
fn people(m: &Mode) -> Vec<String> {
    let line = |(name, s): (String, &Seat)| format!("{name} {} {}", s.model(), s.effort);
    m.people().into_iter().map(line).collect()
}

#[test]
fn a_depth_seats_its_people_their_models_and_efforts() {
    let on = AdapterConfig::default();
    let quick = sit("review", &start("review", Depth::Quick), &on);
    assert_eq!(
        people(&quick),
        [
            "bugs sonnet medium",
            "merge sonnet medium",
            "verifier opus medium"
        ]
    );
    assert_eq!(quick.verifiers, ["opus"]);
    let standard = sit("review", &start("review", Depth::Standard), &on);
    assert_eq!(
        people(&standard),
        [
            "bugs opus medium",
            "architecture opus medium",
            "merge sonnet medium",
            "verifier sonnet medium"
        ]
    );
    let deep = sit("review", &start("review", Depth::Deep), &on);
    assert_eq!(deep.roster.len(), 4);
    assert_eq!(deep.verifiers, ["sonnet", "opus"]);
    assert!(people(&deep).iter().all(|p| p.ends_with(" high")));

    let picked = |depth, lenses: &[&str]| Start {
        lenses: lenses.iter().map(|l| l.to_string()).collect(),
        ..start("review", depth)
    };
    let lenses = sit("review", &picked(Depth::Standard, &["docs", "risks"]), &on);
    assert_eq!(names(&lenses.roster), ["docs", "risks"]);
    let one = sit("review", &picked(Depth::Quick, &["docs"]), &on);
    assert_eq!(people(&one)[0], "docs sonnet medium");

    let quick = Start {
        lenses: vec!["bugs".into()],
        ..start("dialectic", Depth::Quick)
    };
    assert_eq!(
        people(&sit("dialectic", &quick, &all_on())),
        [
            "thesis opus medium",
            "antithesis codex medium",
            "challenger antigravity medium",
            "judge sonnet medium"
        ]
    );
    let triage = sit("triage", &start("triage", Depth::Standard), &on);
    assert_eq!(triage.roster.len(), 4);
    let brainstorm = sit("brainstorm", &start("brainstorm", Depth::Deep), &on);
    assert_eq!(
        people(&brainstorm)[4..],
        ["cluster sonnet high", "ranker opus high"]
    );
}

#[test]
fn a_choice_for_all_and_by_name_goes_over_the_mode_and_the_depth() {
    let with = |who_: serde_json::Value, depth| Start {
        who: who(who_),
        ..start("review", depth)
    };
    let s = with(
        json!({"agent": {"provider": "codex", "model": "gpt-5.5", "effort": "xhigh"},
            "agents": {"bugs": {"provider": "claude", "model": "opus", "effort": "max"},
                "verifier": {"provider": "antigravity"}, "merge": {"effort": "medium"}}}),
        Depth::Quick,
    );
    let m = sit("review", &s, &all_on());
    assert_eq!(
        people(&m),
        [
            "bugs opus max",
            "merge codex:gpt-5.5 medium",
            "verifier antigravity xhigh"
        ]
    );
    assert_eq!(m.verifiers, ["antigravity"], "nobody else verifies");

    let effort = with(json!({"agent": {"effort": "max"}}), Depth::Deep);
    let m = sit("review", &effort, &all_on());
    assert_eq!(people(&m)[0], "bugs opus max");
    assert_eq!(
        people(&m)[4],
        "merge sonnet high",
        "a model that has no such effort keeps the depth's"
    );
    let haiku = with(json!({"agent": {"model": "haiku"}}), Depth::Quick);
    let m = sit("review", &haiku, &all_on());
    assert_eq!(
        people(&m)[0],
        "bugs haiku ",
        "a model without efforts gets none"
    );

    let triage = Start {
        who: who(json!({"agent": {"provider": "codex"}})),
        ..start("triage", Depth::Deep)
    };
    let m = sit("triage", &triage, &all_on());
    assert!(m.people().iter().all(|(_, s)| s.model() == "codex"));
}

#[test]
fn an_agent_that_is_off_leaves_its_place_to_one_that_is_on() {
    let codex = AdapterConfig {
        claude: false,
        codex: true,
        ..AdapterConfig::default()
    };
    let m = sit("review", &start("review", Depth::Deep), &codex);
    assert!(m.people().iter().all(|(_, s)| s.model() == "codex"));
    assert_eq!(m.verifiers, ["codex"]);
}

#[test]
fn a_choice_that_cannot_work_is_refused_with_its_reason_before_the_start() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.git(&repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
    sb.state
        .set_block(crate::chat_settings::BLOCK, preset())
        .unwrap();
    let set = |codex: bool, cli: &str| {
        let config = AdapterConfig {
            cli: [(CODEX.id.into(), cli.into())].into(),
            codex,
            ..AdapterConfig::default()
        };
        sb.state.set_block(adapters::BLOCK, config).unwrap();
    };
    let look = |who_: serde_json::Value| {
        let s = Start {
            repo: repo.display().to_string(),
            branch: "main".into(),
            base: "main".into(),
            who: who(who_),
            ..start("review", Depth::Deep)
        };
        preview(&sb.state, &s, &Default::default()).unwrap()
    };
    let refused = |who_| {
        let pv = look(who_);
        assert!(!pv.seats.is_empty(), "who was chosen shows with the reason");
        pv.fault.unwrap()
    };

    set(false, "");
    let codex = json!({"agents": {"verifier": {"provider": "codex"}}});
    assert_eq!(
        refused(codex.clone()),
        "Codex is off in Settings › Installed agents."
    );
    set(true, "/nowhere/codex");
    assert_eq!(
        refused(codex.clone()),
        "Codex is not installed: see Installed agents in Settings"
    );
    let exe = sb.path("codex");
    std::fs::write(&exe, "").unwrap();
    set(true, &exe.display().to_string());
    let pv = look(codex);
    let verifier = pv.seats.iter().find(|s| s.role == "verifier").unwrap();
    assert_eq!((&*verifier.provider, pv.fault), (CODEX.id, None));
    assert_eq!(
        refused(json!({"agents": {"bugs": {"model": "gpt-5.5"}}})),
        "bugs: Claude has no model gpt-5.5: use opus, sonnet, haiku"
    );
    assert_eq!(
        refused(json!({"agents": {"merge": {"effort": "max"}}})),
        "merge: Claude has no effort max: use medium, high"
    );
    assert_eq!(
        refused(json!({"agents": {"bugs": {"model": "haiku", "effort": "high"}}})),
        "bugs: haiku takes no effort"
    );
    assert_eq!(
        refused(json!({"agent": {"effort": "highest"}})),
        "No participant takes effort highest"
    );
}

#[test]
fn a_choice_for_an_agent_that_is_off_goes_with_its_model_and_effort() {
    let chosen = who(json!({
        "agent": {"provider": "codex", "model": "gpt-5.5", "effort": "xhigh"},
        "agents": {"bugs": {"effort": "max"}, "merge": {"provider": "codex", "effort": "low"}},
    }));
    assert_eq!(chosen.clone().on(&all_on()), chosen);
    let left = who(json!({"agents": {"bugs": {"effort": "max"}}}));
    assert_eq!(chosen.on(&AdapterConfig::default()), left);
}

#[test]
fn no_choice_brings_an_agent_past_the_trust_of_the_subject() {
    let sb = Sandbox::new();
    let exe = sb.path("cli");
    std::fs::write(&exe, "").unwrap();
    let cli = [CODEX.id, ANTIGRAVITY.id].map(|id| (id.into(), exe.display().to_string()));
    let config = AdapterConfig {
        cli: cli.into(),
        ..all_on()
    };
    sb.state.set_block(adapters::BLOCK, config).unwrap();
    let repo = sb.path("r");
    std::fs::create_dir_all(repo.join(".codex")).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "a", "a", "a");
    let s = |who_: serde_json::Value| Start {
        repo: repo.display().to_string(),
        branch: "main".into(),
        base: "main".into(),
        untrusted: true,
        who: who(who_),
        ..start("review", Depth::Deep)
    };
    let agents = |s: &Start| {
        let pv = preview(&sb.state, s, &Default::default()).unwrap();
        let mut all: Vec<_> = pv.seats.iter().map(|s| s.model()).collect();
        all.dedup();
        (all, pv.limits)
    };
    let agy = s(json!({"agent": {"provider": "antigravity"}}));
    let (all, limits) = agents(&agy);
    assert!(!all.contains(&"antigravity".into()), "{all:?}");
    assert!(limits[0].contains("where agents may work"), "{limits:?}");
    let codex = s(json!({"agent": {"provider": "codex", "model": "gpt-5.5", "effort": "xhigh"}}));
    assert_eq!(agents(&codex), (vec!["codex:gpt-5.5".into()], vec![]));

    std::fs::write(repo.join(".codex/config.toml"), "model = \"x\"\n").unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "settings"]);
    let (all, limits) = agents(&codex);
    assert_eq!(all, ["opus", "sonnet"], "the model goes with its agent");
    assert!(limits[0].contains("not accepted"), "{limits:?}");

    sb.state
        .set_block(crate::chat_settings::BLOCK, preset())
        .unwrap();
    let effort = Start {
        codex: true,
        ..s(json!({"agent": {"effort": "max"}}))
    };
    let pv = preview(&sb.state, &effort, &Default::default()).unwrap();
    assert!(!pv.limits.is_empty(), "Codex would have verified");
    let of = |role| pv.seats.iter().find(|s| s.role == role).unwrap();
    assert_eq!(
        (&*of("bugs").effort, &*of("merge").effort),
        ("max", "high"),
        "who stands in keeps to the efforts of its model"
    );
}

#[test]
fn an_older_machine_says_nobody_and_an_older_start_chooses_nobody() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    std::fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.commit(&repo, "a", "a", "a");
    let s = Start {
        repo: repo.display().to_string(),
        branch: "main".into(),
        base: "main".into(),
        ..start("review", Depth::Deep)
    };
    let pv = preview(&sb.state, &s, &Default::default()).unwrap();
    let mut old = serde_json::to_value(&pv).unwrap();
    old.as_object_mut()
        .unwrap()
        .retain(|k, _| k != "seats" && k != "limits");
    let old: Preview = serde_json::from_value(old).unwrap();
    assert!(!pv.seats.is_empty() && old.seats.is_empty() && old.limits.is_empty());
    let sent = serde_json::to_value(&s).unwrap();
    assert!(sent.get("who").is_none(), "{sent}");
    assert!(
        serde_json::from_value::<Start>(sent)
            .unwrap()
            .who
            .is_empty()
    );
}
