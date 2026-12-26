//! Who takes part is chosen: agents of three providers in one run.

use detached_core::council::record::Event;
use detached_core::council::seats::Choice;

use super::*;

fn choice(v: serde_json::Value) -> Choice {
    serde_json::from_value(v).unwrap()
}

#[gpui::test]
fn chosen_agents_of_three_providers_sit_in_one_run_and_in_its_next_round(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    debate::three_providers(&f);
    mode(&f, "review", &["find", "merge", "verify"], &["f1", "f2"]);
    let found = format!("{};{}", finding(1, LINE), done());
    role(&f, "f1", &format!("fake: effort;read a.txt;{found}"));
    role(&f, "f2", &format!("acp: effort;run x;{found}"));
    let group = json!({"action": "report_group", "args": {"ids": ["f1-1", "f2-1"]}});
    let merge = format!("acp: effort;run x;act {group};{}", done());
    role(&f, "merge", &merge);
    let verdict = format!("{};{}", verdict("f1-1", "confirmed"), done());
    role(&f, "verifier", &format!("acp: effort;run x;{verdict}"));
    let who = choice(json!({
        "agent": {"provider": "codex", "effort": "low"},
        "agents": {
            "f1": {"provider": "claude", "model": "sonnet"},
            "verifier": {"provider": "antigravity", "model": "gemini-4-neon", "effort": "xhigh"},
        },
    }));
    let s = Start {
        repo: f.repo.clone(),
        branch: "feat".into(),
        base: "main".into(),
        mode: "review".into(),
        who: who.clone(),
        ..Start::default()
    };
    let p = cx.update(|cx| live::start(s, cx));
    let s = ended(&p, cx);
    let took: Vec<_> = (s.participants.iter())
        .map(|p| (p.role.as_str(), p.model.as_str(), p.status))
        .collect();
    assert_eq!(
        took,
        [
            ("f1", "sonnet", Status::Done),
            ("f2", "codex", Status::Done),
            ("merge", "codex", Status::Done),
            ("verifier", "antigravity:gemini-4-neon", Status::Done),
        ],
        "{:?}",
        s.timeline
    );
    let efforts = p.read_with(cx, |p, _| {
        let said = p.events().iter().filter_map(|(_, e)| match e {
            Event::Activity { participant, text } => Some(format!("{participant}: {text}")),
            _ => None,
        });
        said.collect::<Vec<_>>()
    });
    for told in ["f1: effort low", "f2: low", "merge: low"] {
        assert!(efforts.iter().any(|e| e == told), "{told}: {efforts:?}");
    }
    let verifier = |e: &String| e.starts_with("verify-") && e.ends_with(": xhigh");
    assert!(efforts.iter().any(verifier), "{efforts:?}");

    let state = replayed(&f, &p, cx);
    let recorded = state.participants.iter().map(|p| p.effort.as_str());
    let recorded: Vec<_> = recorded.collect();
    assert_eq!(recorded, ["low", "low", "low", "xhigh"]);
    assert_eq!(state.started.as_ref().unwrap().who, who);
    let task = p.read_with(cx, |p, _| p.task.clone());
    let rounds = super::super::Rounds {
        runs: vec![],
        errors: vec![],
        tasks: Default::default(),
        records: [((task.clone(), "r1".to_string()), state)].into(),
    };
    assert_eq!(rounds.next(&task).unwrap().who, who);
}

#[gpui::test]
fn an_agent_that_is_off_or_missing_starts_no_run_for_another_agent(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let refused = |provider: &str, cx: &mut TestAppContext| {
        let s = Start {
            repo: f.repo.clone(),
            branch: "feat".into(),
            base: "main".into(),
            mode: "review".into(),
            who: choice(json!({"agent": {"provider": provider}})),
            ..Start::default()
        };
        let p = cx.update(|cx| live::start(s, cx));
        wait_for(cx, LONG, |cx| matches!(p.read(cx).phase, Phase::Failed(_)));
        p.read_with(cx, |p, _| {
            assert!(p.live.is_empty() && p.events().is_empty());
            let Phase::Failed(why) = &p.phase else {
                unreachable!()
            };
            why.clone()
        })
    };
    assert_eq!(
        refused("codex", cx),
        "Codex is off in Settings › Installed agents."
    );
    f.core
        .change_block(BLOCK, |c: &mut Config| {
            c.codex = true;
            c.cli.insert(CODEX.id.into(), "/nowhere/codex".into());
        })
        .unwrap();
    assert_eq!(
        refused("codex", cx),
        "Codex is not installed: see Installed agents in Settings"
    );
}
