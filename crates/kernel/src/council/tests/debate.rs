//! Multi-model debate tests on fake agents: three-provider seating, rebuttal round stop,
//! evidence-gated position change, and the read-only scout facts board.

use detached_core::adapters::ANTIGRAVITY;
use detached_core::council::debate;
use detached_core::council::run::Over;
use detached_core::host::Synthesis;
use serde_json::Value;

use super::*;

const QUESTION: &str = "Should x stay one?";

fn ask(f: &Fixture, cx: &mut TestAppContext) -> Entity<Council> {
    let s = Start {
        repo: f.repo.clone(),
        branch: "feat".into(),
        base: "feat".into(),
        mode: "dialectic".into(),
        over: Over::Question(QUESTION.into()),
        ..Start::default()
    };
    cx.update(|cx| live::start(s, cx))
}

fn noted(note: &str) -> String {
    let done = json!({"action": "done", "args": {"nothing_found": false, "note": note}});
    format!("act {done}")
}

fn data(f: &Fixture, p: &Entity<Council>, name: &str, cx: &mut TestAppContext) -> Value {
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let file = record_dir(f, &task, &run).join(format!("brief/{name}.md"));
    let brief = std::fs::read_to_string(file).unwrap();
    let start = brief.find("```json\n").unwrap() + 8;
    let end = brief[start..].find("\n```").unwrap() + start;
    serde_json::from_str(&brief[start..end]).unwrap()
}

fn judge(f: &Fixture, why: &str) {
    let syn = Synthesis {
        recommendation: "Keep x one".into(),
        why: why.into(),
    };
    let s = json!({"action": "report_synthesis", "args": syn});
    role(f, "judge", &format!("fake: act {s};{}", done()));
}

pub(super) fn three_providers(f: &Fixture) {
    let fake_acp = detached_acp::testutil::fake();
    detached_acp::testutil::install_as(&f.core, CODEX.adapter().unwrap(), &fake_acp, "2.6.0");
    let fake_claude = detached_core::testutil::claude::fake();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), fake_claude.display().to_string()),
            (CODEX.id.into(), fake_acp.display().to_string()),
            (ANTIGRAVITY.id.into(), fake_acp.display().to_string()),
        ]
        .into(),
        claude: true,
        codex: true,
        codex_acp: true,
        antigravity: true,
        ..Config::default()
    };
    f.core.set_block(BLOCK, config).unwrap();
}

#[gpui::test]
fn dialectic_seats_three_enabled_providers(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    three_providers(&f);
    role(&f, "thesis", &format!("fake: {}", noted("THESIS")));
    role(&f, "antithesis", &format!("acp: {}", noted("ANTI")));
    role(&f, "challenger", &format!("acp: {}", noted("THIRD")));
    let agree = noted("POSITION: agree\nOBJECTION: none\nAll agree.");
    role(&f, "rebuttal", &format!("fake: {agree}\nacp: {agree}"));
    judge(&f, "All three providers agreed.");

    let s = ended(&ask(&f, cx), cx);
    let seats: Vec<(&str, &str)> = s
        .started
        .as_ref()
        .unwrap()
        .seats
        .iter()
        .map(|seat| (seat.role.as_str(), seat.provider.as_str()))
        .collect();
    assert_eq!(
        seats,
        [
            ("thesis", CLAUDE.id),
            ("antithesis", CODEX.id),
            ("challenger", ANTIGRAVITY.id),
        ]
    );
    assert_eq!(s.cases().len(), 3);
    let rebuts: Vec<&str> = s
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Rebut)
        .map(|p| p.name.as_str())
        .collect();
    assert_eq!(
        rebuts,
        ["rebut-thesis", "rebut-antithesis", "rebut-challenger"]
    );
    assert!(s.synthesis.is_some());
}

#[gpui::test]
fn rebuttal_runs_two_rounds_on_new_objection_and_stops_early_on_agreement_or_no_objection(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    role(&f, "thesis", &format!("fake: {}", noted("FOR")));
    role(&f, "antithesis", &format!("fake: {}", noted("AGAINST")));
    judge(&f, "Weighed both.");

    // New objection in round 1 runs round 2, then stops at the 2-round cap.
    role(
        &f,
        "rebuttal",
        &format!(
            "fake: {}",
            noted("POSITION: unchanged\nOBJECTION: Mutex contention under load")
        ),
    );
    let p = ask(&f, cx);
    let s = ended(&p, cx);
    let names: Vec<&str> = s
        .participants
        .iter()
        .filter(|p| p.stage == Stage::Rebut)
        .map(|p| p.name.as_str())
        .collect();
    assert!(
        names.contains(&"rebut-thesis") && names.contains(&"rebut2-thesis"),
        "{names:?}"
    );
    assert!(!names.iter().any(|n| n.starts_with("rebut3-")), "{names:?}");
    let r2 = data(&f, &p, "rebut2-thesis", cx);
    assert_eq!(r2["round"], 2);
    assert!(
        r2["prior_rebuttals"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
    );
    let summary = debate::summarize(&s);
    assert!(
        summary
            .open_disagreements
            .iter()
            .any(|d| d.contains("Mutex contention")),
        "{:?}",
        summary.open_disagreements
    );

    // All agree -> stops after round 1 even if an objection line is present.
    role(
        &f,
        "rebuttal",
        &format!("fake: {}", noted("POSITION: agree\nOBJECTION: minor")),
    );
    let s = ended(&ask(&f, cx), cx);
    assert!(!s.participants.iter().any(|p| p.name.starts_with("rebut2-")));

    // No new objection -> stops after round 1.
    role(
        &f,
        "rebuttal",
        &format!("fake: {}", noted("POSITION: unchanged\nOBJECTION: none")),
    );
    let s = ended(&ask(&f, cx), cx);
    assert!(!s.participants.iter().any(|p| p.name.starts_with("rebut2-")));
}

#[gpui::test]
fn changed_position_requires_cited_evidence_and_shows_in_summary(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    role(&f, "thesis", &format!("fake: {}", noted("FOR")));
    role(&f, "antithesis", &format!("fake: {}", noted("AGAINST")));
    judge(&f, "Thesis shifted after evidence.");

    // Without cited evidence, a changed position is rejected and degrades after retries.
    role(
        &f,
        "rebuttal",
        &format!("fake: {}", noted("POSITION: changed\nI changed my mind.")),
    );
    let s = ended(&ask(&f, cx), cx);
    let rt = s
        .participants
        .iter()
        .find(|p| p.name == "rebut-thesis")
        .unwrap();
    assert_eq!(rt.status, Status::Degraded);
    let cause = s
        .timeline
        .iter()
        .find(|e| e.kind == "attempt" && e.agent == "rebut-thesis")
        .map(|e| e.text.as_str());
    assert_eq!(
        cause,
        Some("It called `done` without citing the argument or evidence for its changed position.")
    );

    // Retrying with cited evidence succeeds and propagates to the judge and summary.
    let bad = noted("POSITION: changed\nNo citation");
    let good =
        noted("POSITION: changed\nEVIDENCE: cargo test foo failed at a.txt:1\nOBJECTION: none");
    role(&f, "rebuttal", &format!("fake: {bad}\nfake-resume: {good}"));
    let p = ask(&f, cx);
    let s = ended(&p, cx);
    let rt = s
        .participants
        .iter()
        .find(|p| p.name == "rebut-thesis")
        .unwrap();
    assert_eq!((rt.status, rt.attempt), (Status::Done, 2));
    let sid = rt.session.as_deref().unwrap();
    let file = format!("{sid}.jsonl");
    let transcript = walk(&f.dir.path().join("claude-config/projects"))
        .into_iter()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(file.as_str()))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .unwrap_or_default();
    assert!(
        transcript.contains(
            "Previous attempt failed: It called `done` without citing the argument or evidence for its changed position."
        ),
        "{transcript}"
    );
    let synth = data(&f, &p, "synthesize", cx);
    assert!(
        synth["position_changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["by"] == "thesis" && c["evidence"] == "cargo test foo failed at a.txt:1"),
        "{synth}"
    );
    let summary = live::summary("r1", "Dialectic", &s, None, true);
    assert!(
        summary.contains("changed mind (thesis): cargo test foo failed at a.txt:1"),
        "{summary}"
    );
}

#[gpui::test]
fn scouts_share_capped_facts_board_and_never_repeat_answered_question(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    role(
        &f,
        "thesis",
        &format!("fake: {}", noted("FOR\nSCOUT: Where is x defined?")),
    );
    role(
        &f,
        "antithesis",
        &format!("fake: {}", noted("AGAINST\nSCOUT: where is x defined")),
    );
    let long_fact = format!(
        "a.txt:1 defines let x = 1 {}",
        std::iter::repeat_n("detail", 450)
            .collect::<Vec<_>>()
            .join(" ")
    );
    role(&f, "scout", &format!("fake: {}", noted(&long_fact)));
    // Rebuttal asks the exact same already-answered question again: scout must not re-run.
    role(
        &f,
        "rebuttal",
        &format!(
            "fake: {}",
            noted("POSITION: unchanged\nOBJECTION: none\nSCOUT: Where is x defined?")
        ),
    );
    judge(&f, "Scout settled the location.");

    let p = ask(&f, cx);
    let s = ended(&p, cx);
    let scouts: Vec<_> = s
        .participants
        .iter()
        .filter(|p| p.role == debate::SCOUT_ROLE)
        .collect();
    assert_eq!(scouts.len(), 1, "answered once and never asked again");
    assert_eq!(scouts[0].model, "haiku");
    assert_eq!(s.facts.len(), 1);
    assert_eq!(s.facts[0].question, "Where is x defined?");
    assert!(s.facts[0].answer.starts_with("a.txt:1 defines let x = 1"));
    assert!(s.facts[0].answer.ends_with('…'));
    assert!(s.facts[0].answer.split_whitespace().count() <= debate::SCOUT_MAX_TOKENS);
    assert_eq!(s.cases().len(), 2, "scout does not appear as a case");

    for side in ["rebut-thesis", "rebut-antithesis", "synthesize"] {
        let brief = data(&f, &p, side, cx);
        let board = brief["facts_board"].as_array().unwrap();
        assert_eq!(board.len(), 1, "{side}: {brief}");
        assert_eq!(board[0]["question"], "Where is x defined?");
    }
}

#[gpui::test]
fn only_sides_that_made_their_case_are_answered(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    three_providers(&f);
    role(&f, "thesis", &format!("fake: {}", noted("THESIS")));
    role(&f, "antithesis", &format!("acp: {}", noted("ANTI")));
    role(&f, "challenger", "acp: say no-done");
    let agree = noted("POSITION: agree\nOBJECTION: none\nAll agree.");
    role(&f, "rebuttal", &format!("fake: {agree}\nacp: {agree}"));
    judge(&f, "Two sides.");
    let rebuts = |s: &State| -> Vec<String> {
        let all = s.participants.iter().filter(|p| p.stage == Stage::Rebut);
        all.map(|p| p.name.clone()).collect()
    };
    let p = ask(&f, cx);
    let s = ended(&p, cx);
    assert_eq!(rebuts(&s), ["rebut-thesis", "rebut-antithesis"]);
    let others = &data(&f, &p, "rebut-thesis", cx)["others"];
    assert_eq!(others.as_array().unwrap().len(), 1);

    role(&f, "antithesis", "acp: say no-done");
    let s = ended(&ask(&f, cx), cx);
    assert_eq!(rebuts(&s), [""; 0]);
    assert!(s.synthesis.is_some());
}

#[gpui::test]
fn inactive_council_actions_are_rejected(cx: &mut TestAppContext) {
    use crate::calls::{CouncilAction, Scope};

    let f = boot(cx);
    trust(&f);
    codex(&f);
    role(&f, "thesis", &format!("fake: {}", noted("FOR")));
    let agree = noted("POSITION: agree\nOBJECTION: none");
    let object = noted("POSITION: unchanged\nOBJECTION: Mutex contention");
    role(&f, "antithesis", &format!("acp: {object}"));
    role(
        &f,
        "rebuttal",
        &format!("fake: first r1a fail boom; wait r2; {agree}"),
    );
    judge(&f, "Weighed both.");

    let p = ask(&f, cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.live
            .iter()
            .any(|l| l.name == "rebut2-thesis" && l.status == live::Status::Running)
            && p.live
                .iter()
                .any(|l| l.name == "rebut-thesis" && l.status == live::Status::Degraded)
    });

    let (scope, id) = p.read_with(cx, |p, _| {
        (Scope::local(p.scope().workspace.clone()), p.id())
    });
    let act = |cx: &mut TestAppContext, action: CouncilAction| {
        let task = cx.update(|cx| scope.council_action(cx, id.clone(), action));
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(task)
    };

    assert!(act(cx, CouncilAction::Retry("rebut-thesis".into())).is_err());
    assert_eq!(
        p.read_with(cx, |p, _| p
            .live
            .iter()
            .find(|l| l.name == "rebut-thesis")
            .unwrap()
            .status),
        live::Status::Degraded
    );
    assert!(act(cx, CouncilAction::Resume).is_err());

    std::fs::write(f.dir.path().join("claude-config/r2"), "").unwrap();
    let _ = ended(&p, cx);
    assert!(act(cx, CouncilAction::Stop).is_err());
    assert!(act(cx, CouncilAction::Resume).is_err());
    assert!(act(cx, CouncilAction::Retry("rebut-thesis".into())).is_err());
}
