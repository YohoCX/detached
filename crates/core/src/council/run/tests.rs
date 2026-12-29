use super::*;
use crate::git::testutil::Sandbox;

#[test]
fn a_council_without_a_base_compares_with_the_default_branch() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.git(&repo, &["branch", "-qm", "trunk"]);
    for step in [
        "update-ref refs/remotes/origin/trunk trunk",
        "remote set-head origin trunk",
        "checkout -qb topic",
    ] {
        sb.git(&repo, &step.split(' ').collect::<Vec<_>>());
    }
    let act: CouncilAct = serde_json::from_value(json!({
        "mode": "review",
        "over": {"branch": {"branch": "topic"}},
        "intent": "find bugs",
        "focus": "races",
    }))
    .unwrap();
    let start = start_of(&sb.state, &act, repo.to_str().unwrap()).unwrap();
    assert_eq!(start.base, "trunk");
    let start = Start {
        base: String::new(),
        ..start
    };
    assert_eq!(subject(&sb.state, &start, None).unwrap().base, "trunk");
}

#[test]
fn ids_made_in_one_millisecond_differ() {
    let ids: std::collections::HashSet<_> = (0..100).map(|_| id("recheck")).collect();
    assert_eq!(ids.len(), 100);
}

#[test]
fn an_mr_s_issue_s_document_s_or_question_s_task_is_never_a_branch_s() {
    let of = |over| {
        task_of(&Start {
            over,
            ..Start::default()
        })
    };
    let (mr, issue) = (of(Over::Mr(7)), of(Over::Issue(7)));
    let doc = of(Over::Document("PLAN.md".into()));
    let text = "Why? ".repeat(20);
    let q = of(Over::Question(text.clone()));
    assert_eq!(
        q,
        format!(
            "question_{}-{}",
            "Why--".repeat(8),
            &crate::hash::sha256_hex(&text)[..8]
        )
    );
    for branch in [
        "mr-7",
        "mr/7",
        "mr_7",
        "issue_7",
        "doc_PLAN.md",
        "PLAN.md",
        &q,
    ] {
        assert!(
            ![&mr, &issue, &doc, &q].contains(&&task(branch)),
            "{branch}"
        );
    }
}

#[test]
fn a_task_s_name_never_ends_in_a_dot_or_a_space() {
    let q = |text: &str| {
        task_of(&Start {
            over: Over::Question(text.into()),
            ..Start::default()
        })
    };
    let hashed = |prefix: &str, text: &str| {
        format!("question_{prefix}-{}", &crate::hash::sha256_hex(text)[..8])
    };
    assert_eq!(q("alpha"), "question_alpha");
    assert_eq!(
        q("Is it done. Or is it?"),
        hashed("Is-it-done.-Or-is-it-", "Is it done. Or is it?")
    );
    assert_eq!(q("Keep x one..."), hashed("Keep-x-one", "Keep x one..."));
    let long = format!("{}. and more", "a".repeat(39));
    assert_eq!(q(&long), hashed(&"a".repeat(39), &long));
    assert_eq!(q("x "), hashed("x-", "x "));
    assert_eq!(task("PLAN."), "PLAN");
}

#[test]
fn accepting_a_head_covers_the_local_settings_its_finders_get() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(repo.join(".claude")).unwrap();
    sb.git(&repo, &["init", "-q"]);
    fs::write(repo.join(".gitignore"), "settings.local.json\n").unwrap();
    let hook = r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "x"}]}]}}"#;
    fs::write(repo.join(".claude/settings.json"), hook).unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "a"]);
    fs::write(repo.join(LOCAL), r#"{"env": {"FROM_LOCAL": "yes"}}"#).unwrap();
    let s = Start {
        repo: repo.display().to_string(),
        branch: "main".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let pv = seats::preview(&sb.state, &s, &Default::default()).unwrap();
    assert!(!pv.accepted && pv.items.iter().any(|i| i.contains("FROM_LOCAL")));
    accept(&sb.state, &pv).unwrap();
    let head = pv.subject.head_sha.clone();
    let (tree, _) = tree::finder(&sb.state, &repo, "run", "f1", &head).unwrap();
    copy_local(&repo, &tree).unwrap();
    let p = trust::project(&sb.state.env(), &tree).unwrap();
    assert!(
        trust::trusted(&sb.state.config_dir, &s.repo, &p),
        "{}",
        p.fingerprint
    );
}

#[test]
fn an_act_starts_a_mode_over_its_subject_on_the_current_branch() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "trunk"]);
    sb.git(&repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
    let act = |mode: &str, over| CouncilAct {
        mode: mode.into(),
        over,
        repo: None,
        intent: Some("gate the MR".into()),
        focus: Some("races".into()),
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    };
    let at = repo.display().to_string();
    let legacy: CouncilAct = serde_json::from_value(json!({
        "mode": "dialectic",
        "over": {"question": "why"},
        "intent": "gate the MR",
        "focus": "races",
        "budget": 1500000
    }))
    .unwrap();
    let s = start_of(&sb.state, &legacy, &at).unwrap();
    assert_eq!((s.branch.as_str(), s.budget), ("trunk", None));
    assert_eq!(s.over, Over::Question("why".into()));
    let q = act("dialectic", CouncilOver::Question("why".into()));
    let b = CouncilOver::Branch {
        branch: "f".into(),
        base: None,
    };
    assert_eq!(
        start_of(&sb.state, &act("gate", b.clone()), &at)
            .unwrap()
            .base,
        "main"
    );
    let wrong = start_of(&sb.state, &act("dialectic", b.clone()), &at).unwrap_err();
    assert!(wrong.to_string().contains("review, gate"), "{wrong}");
    let s = start_of(&sb.state, &act("review", b.clone()), &at).unwrap();
    let ask = s.ask.unwrap();
    assert_eq!(
        (ask.intent.as_str(), ask.focus.as_str()),
        ("gate the MR", "races")
    );
    assert_eq!(
        (s.depth, Start::default().depth),
        (Depth::Standard, Depth::Deep)
    );
    let refused = |a: CouncilAct| start_of(&sb.state, &a, &at).unwrap_err().to_string();
    let blank = CouncilAct {
        focus: Some(" ".into()),
        ..act("review", b.clone())
    };
    assert!(refused(blank).ends_with("`focus`: what to look for"));
    let neither = CouncilAct {
        intent: None,
        focus: None,
        ..act("review", b.clone())
    };
    assert!(refused(neither).contains("`intent` and `focus`"));
    let unknown = CouncilAct {
        lenses: vec!["bugs".into(), "vibes".into()],
        ..act("review", b.clone())
    };
    let said = refused(unknown);
    assert!(
        said.starts_with("No lens vibes: use bugs, architecture, docs, adversarial"),
        "{said}"
    );
    assert!(
        !said.contains("verifier") && !said.contains("review,"),
        "{said}"
    );
    let picked = CouncilAct {
        lenses: vec!["risks".into()],
        depth: Some(Depth::Quick),
        ..act("review", b.clone())
    };
    let s = start_of(&sb.state, &picked, &at).unwrap();
    assert_eq!(
        (s.depth, &s.lenses[..]),
        (Depth::Quick, &["risks".to_string()][..])
    );
    let roster = seats::seated(&sb.state, &s).unwrap().roster;
    assert_eq!(seats::names(&roster), ["risks"]);
    let who = |who: Value| CouncilAct {
        who: serde_json::from_value(who).unwrap(),
        ..picked.clone()
    };
    let chosen = who(json!({"agents": {"risks": {"model": "opus"}}}));
    assert_eq!(start_of(&sb.state, &chosen, &at).unwrap().who, chosen.who);
    assert_eq!(
        refused(who(json!({"agents": {"bugs": {"model": "opus"}}}))),
        "No participant bugs: use risks, merge, verifier"
    );
    assert!(
        refused(CouncilAct {
            lenses: vec!["bugs".into(), "docs".into()],
            depth: Some(Depth::Quick),
            ..act("review", b)
        })
        .contains("at most one lens")
    );
    assert!(
        refused(CouncilAct {
            lenses: vec!["bugs".into()],
            ..q
        })
        .contains("does not take lenses")
    );
    assert!(
        refused(CouncilAct {
            lenses: vec!["bugs".into()],
            ..act("triage", CouncilOver::Issue(1))
        })
        .contains("does not take lenses")
    );
}

#[test]
fn known_lists_only_unchanged_dismissed_deferred_and_rejected_newest_first() {
    use crate::host::{Class, Finding, Severity, Verdict};
    let sb = Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    let lines = |p: &str, n: usize| -> String { (1..=n).map(|i| format!("{p} {i}\n")).collect() };
    sb.commit(&repo, "a.txt", &lines("a", 30), "a");
    let h1 = sb.commit(&repo, "b.txt", &lines("b", 10), "b");
    let dir = dir(&sb.state, &repo, "main", "r1").unwrap();
    let r = Record::create(&dir).unwrap();
    let finding = |file: &str, line: u32, title: &str| Finding {
        severity: Severity::Major,
        class: Class::Correctness,
        title: title.into(),
        body: "b".into(),
        fix: None,
        file: file.into(),
        line,
        end_line: None,
        quote: format!("q {line}"),
        lenses: vec!["bugs".into()],
    };
    let started = record::Started {
        subject: Subject {
            repo: repo.display().to_string(),
            branch: "main".into(),
            remote: false,
            base: "main".into(),
            base_sha: h1.clone(),
            head_sha: h1.clone(),
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: Default::default(),
        cli: None,
        schema: record::SCHEMA,
        limits: vec![],
        priors: vec![],
        untrusted: false,
        budget: None,
        codex: false,
        ask: None,
        depth: Depth::Deep,
        lenses: vec![],
        session: None,
        who: Default::default(),
    };
    r.append(1, &Event::RunStarted(Box::new(started))).unwrap();
    let add = |at: i64, id: &str, f: Finding, v: Judged| {
        r.append(
            at,
            &Event::Finding {
                participant: "f1".into(),
                id: id.into(),
                finding: f,
                unverified: None,
            },
        )
        .unwrap();
        r.append(
            at + 1,
            &Event::Verdict {
                participant: "v1".into(),
                model: "sonnet".into(),
                verdict: Verdict {
                    finding: id.into(),
                    verdict: v,
                    quote: "q".into(),
                    body: None,
                    same_as: None,
                },
                earlier: vec![],
            },
        )
        .unwrap();
    };
    add(
        10,
        "open",
        finding("a.txt", 3, "still open"),
        Judged::Confirmed,
    );
    add(
        20,
        "dism",
        finding("a.txt", 5, "dismissed ok"),
        Judged::Confirmed,
    );
    r.append(
        25,
        &Event::Disposition {
            finding: "dism".into(),
            disposition: record::Disposition::Dismissed,
            reason: Some("by design".into()),
        },
    )
    .unwrap();
    add(
        28,
        "def-ok",
        finding("a.txt", 7, "deferred ok"),
        Judged::Confirmed,
    );
    r.append(
        29,
        &Event::Disposition {
            finding: "def-ok".into(),
            disposition: record::Disposition::Deferred,
            reason: None,
        },
    )
    .unwrap();
    add(
        30,
        "def",
        finding("b.txt", 2, "deferred moved"),
        Judged::Confirmed,
    );
    r.append(
        35,
        &Event::Disposition {
            finding: "def".into(),
            disposition: record::Disposition::Deferred,
            reason: None,
        },
    )
    .unwrap();
    add(
        40,
        "rej",
        finding("a.txt", 10, "rejected ok"),
        Judged::Rejected,
    );
    add(
        50,
        "imm",
        finding("b.txt", 2, "immaterial moved"),
        Judged::Immaterial,
    );
    add(
        55,
        "imm-ok",
        finding("a.txt", 12, "immaterial ok"),
        Judged::Immaterial,
    );
    add(
        60,
        "pre",
        finding("a.txt", 15, "pre ok"),
        Judged::PreExisting,
    );
    r.append(70, &Event::RunEnded(record::End::Done { gate: None }))
        .unwrap();
    // Shift a.txt lines by +1 without touching them; edit b.txt line 2.
    sb.commit(
        &repo,
        "a.txt",
        &format!("top\n{}", lines("a", 30)),
        "shift a",
    );
    let h2 = sb.commit(
        &repo,
        "b.txt",
        &lines("b", 10).replace("b 2\n", "b 2 changed\n"),
        "edit b",
    );
    let priors = track::priors(&sb.state, &repo, "main", &h2).unwrap();
    let rounds = track::rounds(&sb.state, &repo, "main").unwrap();
    let got = known(&sb.state.env(), &repo, &h2, &priors, &rounds);
    assert_eq!(
        got,
        [
            json!({"title": "pre ok", "at": "a.txt:16"}),
            json!({"title": "immaterial ok", "at": "a.txt:13"}),
            json!({"title": "rejected ok", "at": "a.txt:11"}),
            json!({"title": "deferred ok", "at": "a.txt:8"}),
            json!({"title": "dismissed ok", "at": "a.txt:6"}),
        ]
    );
    // prepare() passes known for review, but omits it for gate and debate modes.
    sb.state
        .set_block(
            marks::BLOCK,
            marks::Council {
                repos: vec![marks::Mark {
                    name: repo.display().to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .unwrap();
    let prep = |mode: &str, run: &str| {
        let s = Start {
            repo: repo.display().to_string(),
            branch: "main".into(),
            base: "main".into(),
            mode: mode.into(),
            ..Default::default()
        };
        prepare(
            &sb.state,
            &s,
            "main",
            run,
            Arc::new(|| Ok(Probe::Passed)),
            &Default::default(),
        )
        .unwrap()
    };
    let rev = prep("review", "r-rev");
    assert_eq!(rev.known.len(), 5);
    assert!(prep("gate", "r-gate").known.is_empty());
    assert!(prep("dialectic", "r-dial").known.is_empty());
    // Truncation keeps the newest KNOWN entries.
    for i in 0..25u32 {
        let at = 100 + i as i64 * 2;
        add(
            at,
            &format!("x{i}"),
            finding("a.txt", 1 + i, &format!("extra {i}")),
            Judged::Rejected,
        );
    }
    let rounds = track::rounds(&sb.state, &repo, "main").unwrap();
    let got = known(&sb.state.env(), &repo, &h2, &priors, &rounds);
    assert_eq!(got.len(), KNOWN);
    assert_eq!(got[0]["title"], "extra 24");
    assert_eq!(got[KNOWN - 1]["title"], "extra 5");
}

#[test]
fn accepting_takes_the_preview_shown_not_the_branch_as_it_is_now() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(repo.join(".claude")).unwrap();
    sb.git(&repo, &["init", "-q"]);
    let settings = |cmd: &str| {
        format!(
            r#"{{"hooks": {{"Stop": [{{"hooks": [{{"type": "command", "command": "{cmd}"}}]}}]}}}}"#
        )
    };
    fs::write(repo.join(".claude/settings.json"), settings("shown")).unwrap();
    sb.git(&repo, &["add", "-A"]);
    sb.git(&repo, &["commit", "-qm", "a"]);
    let s = Start {
        repo: repo.display().to_string(),
        branch: "main".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let shown = seats::preview(&sb.state, &s, &Default::default()).unwrap();
    fs::write(repo.join(".claude/settings.json"), settings("never shown")).unwrap();
    sb.git(&repo, &["commit", "-qam", "b"]);
    accept(&sb.state, &shown).unwrap();
    assert!(
        !seats::preview(&sb.state, &s, &Default::default())
            .unwrap()
            .accepted,
        "the moved head is not accepted"
    );
    sb.git(&repo, &["reset", "-q", "--hard", "HEAD~1"]);
    assert!(
        seats::preview(&sb.state, &s, &Default::default())
            .unwrap()
            .accepted
    );
}

#[test]
fn a_cancel_stops_a_prepare_waiting_on_its_probe_before_any_tree() {
    use std::sync::atomic::Ordering::SeqCst;
    let sb = Sandbox::new();
    let path = sb.clone_pair("r").display().to_string();
    marks::mark_repo(&sb.state, &path).unwrap();
    let s = Start {
        repo: path,
        branch: "main".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let (stop, ended) = (Cancel::default(), Cancel::default());
    let (later, over) = (stop.clone(), ended.clone());
    let hung = Arc::new(move || {
        later.store(true, SeqCst);
        crate::testutil::eventually("the prepare ends", || over.load(SeqCst));
        Ok(Probe::Passed)
    });
    let r = prepare(&sb.state, &s, "t", "run", hung, &stop);
    ended.store(true, SeqCst);
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(!tree::trusted_root(&sb.state, "run").exists());
}

#[test]
fn different_questions_get_distinct_tasks() {
    let q = |text: &str| {
        task_of(&Start {
            over: Over::Question(text.into()),
            ..Start::default()
        })
    };
    let (ru1, ru2) = (q("Как работает поиск?"), q("Почему падает тест?"));
    assert_ne!(ru1, ru2);
    assert_eq!(ru1, q("Как работает поиск?"));
    let prefix = "a".repeat(40);
    assert_ne!(q(&format!("{prefix} one")), q(&format!("{prefix} two")));
    assert_ne!(q("Should it stay?"), q("Should it stay!"));
    for name in [&ru1, &ru2] {
        assert!(name.starts_with("question_"), "{name}");
        assert!(!name.ends_with('.') && !name.ends_with(' '), "{name}");
        assert_ne!(task(name), name.as_str());
    }
}

#[test]
fn an_mr_council_act_starts_on_a_detached_head() {
    let sb = Sandbox::new();
    let repo = sb.path("r");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q", "-b", "main"]);
    sb.git(&repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
    sb.git(&repo, &["checkout", "-q", "--detach", "HEAD"]);
    let at = repo.display().to_string();
    let act = |mode: &str, over| CouncilAct {
        mode: mode.into(),
        over,
        repo: None,
        intent: Some("review the MR".into()),
        focus: Some("races".into()),
        criteria: None,
        paths: vec![],
        depth: None,
        lenses: vec![],
        who: Default::default(),
    };
    let start = start_of(&sb.state, &act("review", CouncilOver::Mr(7)), &at).unwrap();
    assert_eq!(start.over, Over::Mr(7));
    assert!(start.branch.is_empty() && start.base.is_empty());
    let err = start_of(
        &sb.state,
        &act("dialectic", CouncilOver::Question("why".into())),
        &at,
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("detached"), "{err}");
}
