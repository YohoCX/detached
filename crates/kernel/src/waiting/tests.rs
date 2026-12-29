#[test]
fn an_older_hosts_stale_doc_row_still_decodes() {
    let row = r#"{"Doc":{"path":"docs/a.md","title":"a","details":{"covers":[],"newer":1,"latest":"x"}}}"#;
    assert!(matches!(
        serde_json::from_str(row),
        Ok(super::RowKind::Doc(_))
    ));
}

#[test]
fn fix_review_decodes_with_and_without_optional_range_fields() {
    let legacy: super::FixReview =
        serde_json::from_str(r#"{"branch":"fix/a","head":"abc","mergeable":true}"#).unwrap();
    assert_eq!(legacy.oldest, None);
    assert_eq!(legacy.file, None);

    let full = super::FixReview {
        branch: "fix/a".into(),
        head: "def".into(),
        mergeable: false,
        oldest: Some("abc".into()),
        file: Some("src/lib.rs".into()),
    };
    let encoded = serde_json::to_string(&full).unwrap();
    assert_eq!(
        serde_json::from_str::<super::FixReview>(&encoded).unwrap(),
        full
    );
}

fn council_round(
    repo: &str,
    file: Option<&str>,
    end: Option<detached_core::council::record::End>,
) -> detached_core::council::record::State {
    use std::collections::BTreeMap;

    use detached_core::council::mode::Stage;
    use detached_core::council::record::{self, End, Event, Of, Started, State, Subject};
    use detached_core::host::{Class, Finding, Judged, Severity, Verdict};

    let started = Started {
        subject: Subject {
            repo: repo.into(),
            branch: "feat".into(),
            remote: false,
            base: "main".into(),
            base_sha: "a".into(),
            head_sha: "b".into(),
            of: Of::Branch,
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: BTreeMap::new(),
        cli: None,
        schema: record::SCHEMA,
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
    };
    let mut events = vec![
        (1, Event::RunStarted(Box::new(started))),
        (
            2,
            Event::ParticipantStarted {
                participant: "f1".into(),
                role: "f1".into(),
                lenses: vec![],
                stage: Stage::Find,
                model: "opus".into(),
                effort: String::new(),
                actual: None,
                attempt: 1,
                session: None,
            },
        ),
    ];
    if let Some(file) = file {
        events.push((
            3,
            Event::Finding {
                participant: "f1".into(),
                id: "f1-1".into(),
                finding: Finding {
                    severity: Severity::Major,
                    class: Class::Correctness,
                    title: "bug".into(),
                    body: "b".into(),
                    fix: None,
                    file: file.into(),
                    line: 2,
                    end_line: Some(2),
                    quote: "x".into(),
                    lenses: vec!["bugs".into()],
                },
                unverified: None,
            },
        ));
        events.push((
            4,
            Event::Verdict {
                participant: "v1".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: "f1-1".into(),
                    verdict: Judged::Confirmed,
                    quote: "x".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        ));
    }
    if let Some(end) = end {
        if matches!(end, End::Done { .. }) {
            events.push((
                5,
                Event::Reported {
                    participant: "f1".into(),
                    nothing_found: file.is_none(),
                    note: None,
                },
            ));
        }
        events.push((6, Event::RunEnded(end)));
    }
    State::replay(&events)
}

fn council_rounds(
    tasks_in: Vec<(&str, Vec<(&str, detached_core::council::record::State)>)>,
    errors: Vec<String>,
) -> crate::council::Rounds {
    use std::collections::{BTreeMap, BTreeSet};

    use detached_core::council::track;

    use crate::council::{Rounds, Task as CouncilTask};

    let mut tasks = BTreeMap::new();
    let mut records = BTreeMap::new();
    for (task, states) in tasks_in {
        let refs: Vec<(&str, &_)> = states.iter().map(|(r, s)| (*r, s)).collect();
        let entry = CouncilTask {
            rounds: states.iter().map(|(r, _)| (*r).into()).collect(),
            counts: vec![],
            threads: vec![],
            fixes: vec![],
            track: Some(track::track(&refs, &BTreeSet::new())),
            trusted: true,
            unread: None,
            marked: false,
            due: false,
            fixing: BTreeMap::new(),
        };
        for (r, s) in states {
            records.insert((task.into(), r.into()), s);
        }
        tasks.insert(task.into(), entry);
    }
    Rounds {
        runs: vec![],
        errors,
        tasks,
        records,
    }
}

#[gpui::test]
fn seen_council_marks_survive_past_200_and_prune_only_when_gone_or_superseded(
    cx: &mut gpui::TestAppContext,
) {
    use detached_core::council::record::End;
    use detached_core::git::runner::{Kind as Git, out};

    use super::*;
    use crate::council;

    let dir = crate::boot(cx);
    let repo_path = dir.path().join("api");
    std::fs::create_dir(&repo_path).unwrap();
    out(
        &cx.read(|cx| crate::core(cx).env()),
        &repo_path,
        &["init", "-q"],
        Git::Write,
    )
    .unwrap();
    let repo = repo_path.to_string_lossy().into_owned();
    let ws = cx.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    cx.update(|cx| set_checkouts(cx, vec![(RepoInfo::at(&repo), (ws.clone(), MAIN.into()))]));
    crate::wait_until(cx, |cx| Waiting::get(cx).rounds(&repo, cx).is_some());

    let publish = |rounds: council::Rounds, cx: &mut gpui::TestAppContext| {
        let entity = cx.update(|cx| council::rounds(cx, &repo));
        entity.update(cx, |r, cx| {
            r.value = Some(rounds);
            r.error = None;
            cx.notify();
        });
        cx.run_until_parked();
    };
    let waiting = |cx: &gpui::TestAppContext| {
        cx.read(|cx| {
            Waiting::get(cx)
                .entries()
                .filter_map(|e| match &e.kind {
                    Kind::Council { task, round, .. } => Some((task.clone(), round.clone())),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    let has_mark = |r: &str, t: &str, round: &str, cx: &gpui::TestAppContext| {
        cx.read(|cx| ui_state::has(SEEN_COUNCILS, &council_seen_key(r, t, round), cx))
    };

    let done = Some(End::Done { gate: None });
    let r1 = council_round(&repo, Some("a.rs"), done.clone());
    publish(
        council_rounds(vec![("task-0", vec![("r1", r1.clone())])], vec![]),
        cx,
    );
    assert_eq!(waiting(cx), vec![("task-0".into(), "r1".into())]);
    cx.update(|cx| {
        mark_council_seen(&repo, "task-0", "r1", cx);
        mark_council_seen(&repo, "gone", "r1", cx);
        for i in 0..205 {
            mark_council_seen("/other/repo", &format!("other-{i}"), "r1", cx);
        }
        Waiting::global(cx).update(cx, |index, cx| index.rebuild(&repo, cx));
    });
    assert!(waiting(cx).is_empty());
    assert!(has_mark(&repo, "task-0", "r1", cx));

    let r2_running = council_round(&repo, None, None);
    publish(
        council_rounds(
            vec![("task-0", vec![("r1", r1.clone()), ("r2", r2_running)])],
            vec![],
        ),
        cx,
    );
    assert!(waiting(cx).is_empty());
    assert!(has_mark(&repo, "task-0", "r1", cx));
    assert!(!has_mark(&repo, "gone", "r1", cx));
    assert!(has_mark("/other/repo", "other-0", "r1", cx));

    publish(council_rounds(vec![], vec!["transient".into()]), cx);
    assert!(has_mark(&repo, "task-0", "r1", cx));

    let r1_clean = council_round(&repo, None, done.clone());
    let r2_done = council_round(&repo, Some("b.rs"), done);
    publish(
        council_rounds(
            vec![("task-0", vec![("r1", r1_clean), ("r2", r2_done)])],
            vec![],
        ),
        cx,
    );
    assert!(!has_mark(&repo, "task-0", "r1", cx));
    assert_eq!(waiting(cx), vec![("task-0".into(), "r2".into())]);
}

#[gpui::test]
fn failed_rounds_refresh_keeps_waiting(cx: &mut gpui::TestAppContext) {
    use std::collections::BTreeSet;

    use detached_core::council::record::{End, Event};
    use detached_core::council::track;
    use detached_core::git::runner::{Kind as Git, out};

    use super::*;
    use crate::council::{self, Check, FixState};

    let dir = crate::boot(cx);
    let repo_path = dir.path().join("api");
    std::fs::create_dir(&repo_path).unwrap();
    let env = cx.read(|cx| crate::core(cx).env());
    out(&env, &repo_path, &["init", "-q"], Git::Write).unwrap();
    let repo = repo_path.to_string_lossy().into_owned();
    let ws = cx.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    cx.update(|cx| set_checkouts(cx, vec![(RepoInfo::at(&repo), (ws, MAIN.into()))]));
    crate::wait_until(cx, |cx| Waiting::get(cx).rounds(&repo, cx).is_some());

    let done = Some(End::Done { gate: None });
    let mut r_fix = council_round(&repo, Some("a.rs"), done.clone());
    let fix_event = Event::Fix {
        finding: "f1-1".into(),
        branch: "fix/a".into(),
        tree: repo.clone(),
        base: "b".into(),
    };
    r_fix.apply(7, &fix_event);
    let r_open = council_round(&repo, Some("b.rs"), done);
    let mut rounds = council_rounds(
        vec![
            ("task-fix", vec![("r1", r_fix.clone())]),
            ("task-open", vec![("r1", r_open)]),
        ],
        vec![],
    );
    let ready = BTreeSet::from(["r1/f1-1".into()]);
    let fix_task = rounds.tasks.get_mut("task-fix").unwrap();
    fix_task.track = Some(track::track(&[("r1", &r_fix)], &ready));
    let check = Check {
        task: "task-fix".into(),
        run: "r2".into(),
        recorded: true,
        passed: Some(true),
    };
    fix_task.fixing.insert(
        ("r1".into(), "f1-1".into()),
        FixState {
            commits: vec![["c1".into(), "me".into(), "Fix bug".into()]],
            hooks: String::new(),
            check: Some(check),
            dirty: 0,
        },
    );

    let entity = cx.update(|cx| council::rounds(cx, &repo));
    entity.update(cx, |r, cx| {
        r.value = Some(rounds);
        r.error = None;
        cx.notify();
    });
    cx.run_until_parked();

    let waiting = |cx: &gpui::TestAppContext| {
        cx.read(|cx| {
            let (mut fixes, mut councils) = (vec![], vec![]);
            for e in Waiting::get(cx).entries() {
                match &e.kind {
                    Kind::Fix { task, .. } => fixes.push(task.clone()),
                    Kind::Council { task, .. } => councils.push(task.clone()),
                    Kind::Ask { .. } => {}
                }
            }
            (fixes, councils)
        })
    };
    let has_mark = |t: &str, cx: &gpui::TestAppContext| {
        cx.read(|cx| ui_state::has(SEEN_COUNCILS, &council_seen_key(&repo, t, "r1"), cx))
    };
    let reload = |cx: &mut gpui::TestAppContext| {
        let before = entity.read_with(cx, |r, _| r.loads());
        entity.update(cx, |r, cx| r.refresh(cx));
        crate::wait_until(cx, |cx| entity.read(cx).loads() > before);
        cx.run_until_parked();
    };

    let fix = vec!["task-fix".to_owned()];
    let both = vec!["task-fix".to_owned(), "task-open".to_owned()];
    assert_eq!(waiting(cx), (fix.clone(), both.clone()));
    let gone = council_seen_key(&repo, "gone", "r1");
    cx.update(|cx| ui_state::keep(SEEN_COUNCILS, &gone, true, cx));
    assert!(has_mark("gone", cx));

    let revmux = repo_path.join(".revmux");
    std::fs::create_dir(&revmux).unwrap();
    std::fs::write(revmux.join("tasks"), "not a directory").unwrap();
    reload(cx);

    assert!(entity.read_with(cx, |r, _| r.error.is_some()));
    assert!(cx.read(|cx| Waiting::get(cx).rounds(&repo, cx).is_some()));
    assert_eq!(waiting(cx), (fix.clone(), both));
    assert!(has_mark("gone", cx));

    cx.update(|cx| mark_council_seen(&repo, "task-open", "r1", cx));
    assert_eq!(waiting(cx), (fix.clone(), fix));
    assert!(has_mark("gone", cx));

    std::fs::remove_dir_all(&revmux).unwrap();
    reload(cx);

    assert!(entity.read_with(cx, |r, _| r.error.is_none()));
    assert_eq!(waiting(cx), (vec![], vec![]));
    assert!(!has_mark("gone", cx));
}
