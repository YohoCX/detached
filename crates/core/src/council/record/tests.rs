use super::*;
use crate::host::{Class, Severity, Verdict};

fn finding(sev: Severity, file: &str) -> host::Finding {
    host::Finding {
        severity: sev,
        class: Class::Correctness,
        title: format!("t {file}"),
        body: "b".into(),
        fix: None,
        file: file.into(),
        line: 1,
        end_line: None,
        quote: "q".into(),
        lenses: vec![],
    }
}

fn started(p: &str, model: &str, stage: Stage) -> Event {
    Event::ParticipantStarted {
        participant: p.into(),
        role: p.into(),
        lenses: vec![],
        stage,
        model: model.into(),
        effort: "high".into(),
        actual: None,
        attempt: 1,
        session: None,
    }
}

fn verdict(id: &str, v: Judged) -> Event {
    Event::Verdict {
        participant: format!("verify-{id}"),
        model: "sonnet".into(),
        verdict: Verdict {
            finding: id.into(),
            verdict: v,
            quote: "q".into(),
            body: None,
            same_as: None,
        },
        earlier: vec![],
    }
}

fn found(p: &str, id: &str, sev: Severity) -> Event {
    Event::Finding {
        participant: p.into(),
        id: id.into(),
        finding: finding(sev, id),
        unverified: None,
    }
}

#[test]
fn a_log_replays_into_groups_verdicts_and_the_gate() {
    let dir = tempfile::tempdir().unwrap();
    let r = Record::create(dir.path()).unwrap();
    let events = [
        Event::Stage { stage: Stage::Find },
        started("bugs", "opus", Stage::Find),
        started("adv", "claude-opus-4", Stage::Find),
        found("bugs", "bugs-1", Severity::Major),
        found("adv", "adv-1", Severity::Major),
        found("adv", "adv-2", Severity::Minor),
        Event::Reported {
            participant: "bugs".into(),
            nothing_found: false,
            note: None,
        },
        Event::Reported {
            participant: "adv".into(),
            nothing_found: false,
            note: None,
        },
        Event::Stage {
            stage: Stage::Merge,
        },
        Event::Group {
            participant: "merge".into(),
            ids: vec!["bugs-1".into(), "adv-1".into()],
        },
        Event::Stage {
            stage: Stage::Verify,
        },
        verdict("bugs-1", Judged::Rejected),
        verdict("adv-2", Judged::Confirmed),
    ];
    for e in &events {
        r.append(now(), e).unwrap();
    }
    let s = State::replay(&read(dir.path()).unwrap());
    let wire = serde_json::to_value(&s).unwrap();
    let mirror: State = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&mirror).unwrap(), wire);
    assert_eq!(s.heads().count(), 2);
    let group = s.sources("bugs-1");
    assert_eq!(group.len(), 2);
    assert_eq!(corroboration(&group), 1, "two opus sources count once");
    assert_eq!(s.gate(&["critical".into(), "major".into()]), Gate::Ship);
    let run = s.run("t", "r");
    assert_eq!(run.set_aside.len(), 1);
    assert_eq!(run.findings.len(), 1);
    assert_eq!(run.stages.raw.len(), 3);
    assert_eq!(run.stages.lineage[1].merged, Some(0));
    let mut s2 = s.clone();
    s2.apply(0, &verdict("bugs-1", Judged::Refined));
    assert_eq!(s2.gate(&["major".into()]), Gate::Block);
    s2.apply(
        0,
        &Event::Degraded {
            participant: "adv".into(),
            cause: "x".into(),
        },
    );
    assert_eq!(s2.gate(&["major".into()]), Gate::Incomplete);
}

#[test]
fn a_dismissed_finding_does_not_block_a_gate_unless_its_severity_rose() {
    let run = |sev: Severity, dismissed: Option<Severity>| {
        let mut s = State::default();
        let prior = Prior {
            key: "r1/f1-1".into(),
            finding: finding(Severity::Major, "f1-1"),
            gone: false,
            changed: false,
            dismissed,
        };
        let start = Started {
            subject: Subject {
                repo: String::new(),
                branch: "feat".into(),
                remote: false,
                base: "main".into(),
                base_sha: "a".into(),
                head_sha: "b".into(),
                of: Default::default(),
            },
            mode: "gate".into(),
            trusted: true,
            seats: vec![],
            prompts: BTreeMap::new(),
            cli: None,
            schema: SCHEMA,
            limits: vec![],
            priors: vec![prior],
            untrusted: false,
            budget: None,
            codex: false,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        };
        s.apply(0, &Event::RunStarted(Box::new(start)));
        s.apply(0, &started("f1", "opus", Stage::Find));
        s.apply(0, &found("f1", "f1-1", sev));
        s.apply(
            0,
            &Event::Verdict {
                participant: "verify-f1-1".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1-1".into(),
                    verdict: Judged::Confirmed,
                    quote: "q".into(),
                    body: None,
                    same_as: Some("e1".into()),
                },
                earlier: vec!["r1/f1-1".into()],
            },
        );
        s.gate(&["critical".into(), "major".into()])
    };
    assert_eq!(run(Severity::Major, Some(Severity::Major)), Gate::Ship);
    assert_eq!(run(Severity::Critical, Some(Severity::Major)), Gate::Block);
    assert_eq!(run(Severity::Major, None), Gate::Block);
}

#[test]
fn ideas_cluster_rank_on_their_lead_and_a_degraded_cluster_unfolds_them() {
    let mut s = State::default();
    let idea = |p: &str, id: &str| Event::Idea {
        participant: p.into(),
        id: id.into(),
        idea: host::Idea {
            title: id.into(),
            body: "b".into(),
        },
    };
    let rank = |id: &str, value, cost| Event::Rank {
        participant: "rank".into(),
        rank: host::Rank {
            idea: id.into(),
            value,
            cost,
            reason: "r".into(),
        },
    };
    for e in [
        started("a", "opus", Stage::Find),
        idea("a", "a-1"),
        idea("a", "a-2"),
        idea("a", "a-3"),
        started("cluster", "sonnet", Stage::Cluster),
        Event::Group {
            participant: "cluster".into(),
            ids: vec!["a-2".into(), "a-3".into()],
        },
        rank("a-3", 4, 1),
        rank("a-1", 5, 4),
    ] {
        s.apply(0, &e);
    }
    let order: Vec<(&str, usize)> = (s.clusters().iter())
        .map(|(lead, rest)| (lead.idea.title.as_str(), rest.len()))
        .collect();
    assert_eq!(
        order,
        [("a-2", 1), ("a-1", 0)],
        "a member's rank is its lead's"
    );
    s.apply(
        0,
        &Event::Degraded {
            participant: "cluster".into(),
            cause: "x".into(),
        },
    );
    assert_eq!(s.clusters().len(), 3);
    assert_eq!(s.participants[0].raised, 3);
}

#[test]
fn a_model_s_family_drops_its_provider() {
    assert_eq!(family("codex:gpt-5.5"), "gpt-5.5");
    assert_eq!(family("codex"), "codex");
    assert_eq!(family("claude-opus-4-5"), "opus");
    assert_ne!(family("codex"), family("opus"));
}

#[test]
fn the_verifier_runs_on_another_model_than_the_sources() {
    let f = |m: &str| Found {
        id: "x".into(),
        participant: "p".into(),
        model: m.into(),
        finding: finding(Severity::Minor, "a"),
        unverified: None,
        folded: None,
        verdict: None,
        earlier: vec![],
        at: 0,
    };
    let (opus, sonnet) = (f("opus"), f("claude-sonnet-4-5"));
    let vs = ["sonnet".to_string(), "opus".to_string()];
    assert_eq!(verifier(&vs, &[&opus]), ("sonnet".into(), None));
    assert_eq!(verifier(&vs, &[&sonnet]), ("opus".into(), None));
    assert!(verifier(&vs, &[&opus, &sonnet]).1.is_some());
    assert_eq!(corroboration(&[&opus, &sonnet]), 2);
}

#[test]
fn a_group_with_a_repeated_id_folds_the_others_into_it_and_a_degraded_merge_unfolds_all() {
    let mut s = State::default();
    for e in [
        started("bugs", "opus", Stage::Find),
        found("bugs", "bugs-1", Severity::Major),
        found("bugs", "adv-1", Severity::Major),
        started("merge", "sonnet", Stage::Merge),
    ] {
        s.apply(0, &e);
    }
    let ids = ["bugs-1", "bugs-1", "adv-1"].map(String::from).to_vec();
    s.apply(
        0,
        &Event::Group {
            participant: "merge".into(),
            ids,
        },
    );
    let heads: Vec<&str> = s.heads().map(|f| f.id.as_str()).collect();
    assert_eq!(heads, ["bugs-1"]);
    assert_eq!(s.found("adv-1").unwrap().folded.as_deref(), Some("bugs-1"));
    s.apply(
        0,
        &Event::Degraded {
            participant: "merge".into(),
            cause: "x".into(),
        },
    );
    assert_eq!(s.heads().count(), 2);
}

#[test]
fn a_checked_member_leads_its_group_and_a_regroup_carries_the_old_members() {
    let mut s = State::default();
    s.apply(0, &started("a", "opus", Stage::Find));
    let mut bad = found("a", "a-1", Severity::Major);
    if let Event::Finding { unverified, .. } = &mut bad {
        *unverified = Some("the quote is not at a:1".into());
    }
    for e in [
        bad,
        found("a", "a-2", Severity::Major),
        found("a", "a-3", Severity::Major),
    ] {
        s.apply(0, &e);
    }
    let group = |ids: &[&str]| Event::Group {
        participant: "merge".into(),
        ids: ids.iter().map(|i| i.to_string()).collect(),
    };
    s.apply(0, &group(&["a-1", "a-2"]));
    let heads: Vec<&str> = s.heads().map(|f| f.id.as_str()).collect();
    assert_eq!(heads, ["a-2", "a-3"]);
    s.apply(0, &group(&["a-3", "a-2"]));
    assert_eq!(s.heads().count(), 1);
    assert_eq!(s.sources("a-3").len(), 3, "a-1 moved with its leader");
}

#[test]
fn a_torn_line_costs_only_itself() {
    let dir = tempfile::tempdir().unwrap();
    let r = Record::create(dir.path()).unwrap();
    r.append(1, &Event::Resumed).unwrap();
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(dir.path().join("events.jsonl"))
        .unwrap();
    // Cut in the middle of a letter.
    f.write_all(b"{\"at\":\"\xd0").unwrap();
    r.append(2, &Event::RunEnded(End::Interrupted)).unwrap();
    let events: Vec<_> = read(dir.path()).unwrap().into_iter().map(|e| e.1).collect();
    assert_eq!(events, [Event::Resumed, Event::RunEnded(End::Interrupted)]);
}

#[test]
fn dropped_verifiers_keep_their_tokens_and_cost_and_notes_replay() {
    let dir = tempfile::tempdir().unwrap();
    let r = Record::create(dir.path()).unwrap();
    let note = "cross-model verification unavailable";
    let events = [
        started("f1", "opus", Stage::Find),
        Event::Usage {
            participant: "f1".into(),
            tokens: 100,
            cost: Some(0.1),
        },
        started("verify-f1-1", "sonnet", Stage::Verify),
        Event::Usage {
            participant: "verify-f1-1".into(),
            tokens: 250,
            cost: Some(0.25),
        },
        Event::Note { text: note.into() },
        Event::Note { text: note.into() },
        Event::Dropped {
            reason: "tree changed".into(),
        },
        started("verify-f1-1", "sonnet", Stage::Verify),
        Event::Usage {
            participant: "verify-f1-1".into(),
            tokens: 150,
            cost: Some(0.15),
        },
    ];
    for e in &events {
        r.append(now(), e).unwrap();
    }
    let s = State::replay(&read(dir.path()).unwrap());
    assert_eq!(s.dropped_tokens, 250);
    assert!((s.dropped_cost - 0.25).abs() < 1e-9);
    assert_eq!(s.tokens(), 500);
    assert_eq!(s.run("t", "r").tokens, 500);
    assert_eq!(s.notes, [note, "tree changed"]);
    let records = BTreeMap::from([(("t".into(), "r".into()), s)]);
    let stats = super::super::stats::stats(&records);
    assert_eq!(
        stats[&(super::super::stats::By::Mode, String::new())].tokens,
        500
    );
}

#[test]
fn events_after_run_ended_do_not_grow_duration() {
    let mut s = State::default();
    let start = 1_000;
    let end = start + 6 * 60 * 1_000;
    let next_day = start + 24 * 60 * 60 * 1_000;
    s.apply(start, &started("f1", "opus", Stage::Find));
    s.apply(start + 10_000, &found("f1", "f1-1", Severity::Major));
    s.apply(end, &Event::RunEnded(End::Done { gate: None }));
    assert_eq!(s.last, end);
    assert_eq!(s.run("t", "r").duration_ms, 6 * 60 * 1_000);

    let after = [
        Event::Disposition {
            finding: "f1-1".into(),
            disposition: Disposition::Dismissed,
            reason: Some("intended".into()),
        },
        Event::Fix {
            finding: "f1-1".into(),
            branch: "fix/f1-1".into(),
            tree: "/tmp/fix".into(),
            base: "abc".into(),
        },
        Event::Recheck {
            finding: "f1-1".into(),
            run: "r2".into(),
        },
        Event::FixMerged {
            finding: "f1-1".into(),
        },
        Event::FixDiscarded {
            finding: "f1-1".into(),
        },
        Event::Kept {
            participant: "f1".into(),
            branch: "detached-run/r/f1".into(),
            dirty: true,
        },
        Event::BranchDone {
            branch: "detached-run/r/f1".into(),
            merged: true,
        },
    ];
    for (i, e) in after.iter().enumerate() {
        s.apply(next_day + i as i64 * 1_000, e);
    }
    assert_eq!(s.last, end);
    assert_eq!(s.run("t", "r").duration_ms, 6 * 60 * 1_000);
}
