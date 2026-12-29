use std::sync::Arc;

use detached_core::adapters::CLAUDE;
use detached_core::backend::{Kind as SessionKind, Spec};
use detached_core::council::record::{Event, Record, SCHEMA, Started, Subject};
use detached_core::git::testutil::Sandbox;
use detached_core::sessions::{self, MAIN};

use super::*;
use crate::calls::{Machine, ScopeId};
use crate::wait_until;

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

fn seed_round(sb: &Sandbox, ws: &str) -> (String, String) {
    let repos_dir = sb.path("repos");
    std::fs::create_dir_all(&repos_dir).unwrap();
    detached_core::api::add_folder(
        &sb.state,
        Some(ws.to_owned()),
        repos_dir.display().to_string(),
    )
    .unwrap();

    let main_repo = repos_dir.join("api");
    std::fs::create_dir_all(&main_repo).unwrap();
    sb.git(&main_repo, &["init", "-q"]);
    sb.commit(&main_repo, "README.md", "hi\n", "Init");
    let head = sb.git(&main_repo, &["rev-parse", "HEAD"]);

    let tree = sb.path("trees/api");
    sb.git(
        &main_repo,
        &[
            "worktree",
            "add",
            "-qb",
            "feat",
            &tree.display().to_string(),
        ],
    );
    let mission =
        sessions::adopt(&sb.state, ws, "Mission One", &[tree.display().to_string()]).unwrap();

    let round_dir = main_repo.join(".git/detached/council/feat/r1");
    let started = Started {
        subject: Subject {
            repo: main_repo.display().to_string(),
            branch: "feat".into(),
            remote: false,
            base: "main".into(),
            base_sha: head.clone(),
            head_sha: head.clone(),
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: BTreeMap::new(),
        cli: None,
        schema: SCHEMA,
        limits: vec![],
        priors: vec![],
        untrusted: false,
        budget: None,
        codex: false,
        ask: None,
        depth: Default::default(),
        lenses: vec![],
        session: Some(mission.id.clone()),
        who: Default::default(),
    };
    Record::create(&round_dir)
        .unwrap()
        .append(0, &Event::RunStarted(Box::new(started)))
        .unwrap();
    (mission.id, head)
}

#[gpui::test]
fn waiting_mission_ownership_agrees_across_all_entry_kinds_and_callers(
    cx: &mut gpui::TestAppContext,
) {
    let sb = Sandbox::new();
    let ws = sb.state.save_workspace("Work".into(), None).unwrap();
    let (mission, head) = seed_round(&sb, &ws);

    let Sandbox { dir: _dir, state } = sb;
    cx.update(|cx| crate::init(Arc::new(state), cx));
    wait_until(cx, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    cx.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| w.switch(ws.clone(), cx));
    });
    let is_main = |p: &String| p.ends_with("repos/api") || p.ends_with("repos\\api");
    wait_until(cx, |cx| {
        let w = Workspace::get(cx);
        w.id() == Some(ws.as_str())
            && w.loaded()
            && !w.sessions().is_empty()
            && Waiting::get(cx).repos.keys().any(is_main)
    });
    let main_key = cx.read(|cx| {
        Waiting::get(cx)
            .repos
            .keys()
            .find(|p| is_main(p))
            .cloned()
            .unwrap()
    });
    wait_until(cx, |cx| Waiting::get(cx).rounds(&main_key, cx).is_some());

    let scope = ScopeId::local(ws.clone());
    let check = |label: &str, cx: &mut gpui::TestAppContext| {
        let (owned, in_want, in_main, counts, captured) = cx.read(|cx| {
            let owned: Vec<_> = Waiting::get(cx)
                .entries()
                .map(|e| missions(e, cx))
                .collect();
            let in_want = waits_in(&ws, &mission, cx).count();
            let in_main = waits_in(&ws, MAIN, cx).count();
            let counts = session_wait_counts(&scope, cx);
            let mut tr = session::Transcripts::default();
            let snap = capture(&scope, &mut tr, cx);
            let worksets: Vec<_> = snap.entries.values().map(|r| r.worksets.clone()).collect();
            (owned, in_want, in_main, counts, worksets)
        });
        assert_eq!(
            owned,
            vec![vec![(ws.clone(), mission.clone())]],
            "{label}: missions()"
        );
        assert_eq!(in_want, 1, "{label}: waits_in(mission)");
        assert_eq!(in_main, 0, "{label}: waits_in(MAIN)");
        assert_eq!(
            counts.get(&mission),
            Some(&1),
            "{label}: session_wait_counts"
        );
        assert_eq!(captured, vec![vec![mission.clone()]], "{label}: capture");
    };

    // chat ask: owning_chat has mission while session.who.workset is None.
    let chat_session = cx.update(|cx| {
        let c = chat::local(ws.clone(), mission.clone(), main_key.clone(), 0, vec![], cx);
        let s = Session::test_session(Spec::new(&CLAUDE, &main_key, SessionKind::Chat), cx);
        c.update(cx, |c, _| c.sessions.push(s.clone()));
        s.update(cx, |_, cx| {
            ask_added(cx, "ask-chat".into(), &main_key, "Write".into(), false);
        });
        s
    });
    check("chat ask", cx);
    cx.update(|cx| asks_removed(cx, ["ask-chat"]));
    drop(chat_session);

    // worker ask: session.who.workset holds mission.
    let worker_session = cx.update(|cx| {
        let s = Session::test_session(Spec::new(&CLAUDE, &main_key, SessionKind::Chat), cx);
        s.update(cx, |s, cx| {
            s.who.workset = Some((ws.clone(), mission.clone()));
            ask_added(cx, "ask-worker".into(), &main_key, "Write".into(), false);
        });
        s
    });
    check("worker ask", cx);
    cx.update(|cx| asks_removed(cx, ["ask-worker"]));
    drop(worker_session);

    // council finding and ready fix on main_repo whose round_mission is mission.
    let cases = [
        (
            "council finding",
            Kind::Council {
                task: "feat".into(),
                round: "r1".into(),
                finding: "f1".into(),
                count: 1,
            },
        ),
        (
            "ready fix",
            Kind::Fix {
                task: "feat".into(),
                round: "r1".into(),
                finding: "f1".into(),
                title: "Fix it".into(),
                review: FixReview {
                    branch: "fix/a".into(),
                    head,
                    mergeable: true,
                    oldest: None,
                    file: None,
                },
            },
        ),
    ];
    for (label, kind) in cases {
        cx.update(|cx| {
            Waiting::global(cx).update(cx, |w, _| {
                w.repos.get_mut(&main_key).unwrap().entries = vec![Entry {
                    repo: main_key.clone(),
                    scope: None,
                    worksets: vec![],
                    kind,
                }];
            });
        });
        check(label, cx);
    }
    cx.update(|cx| {
        Waiting::global(cx).update(cx, |w, _| {
            w.repos.get_mut(&main_key).unwrap().entries.clear();
        });
    });

    // remote mirror keeps wire worksets as-is, and maps empty worksets to MAIN.
    let remote = ScopeId {
        machine: Machine::Host("peer".into()),
        workspace: ws.clone(),
    };
    let row = |worksets, round: &str| Row {
        repo: main_key.clone(),
        worksets,
        kind: RowKind::Council {
            task: "feat".into(),
            round: round.into(),
            finding: "f1".into(),
            count: 1,
        },
    };
    let snap = Snapshot {
        entries: BTreeMap::from([
            ("m-mission".into(), row(vec![mission.clone()], "r1")),
            ("m-empty".into(), row(vec![], "r2")),
        ]),
        sessions: BTreeMap::new(),
    };
    cx.update(|cx| project(&remote, snap, cx).unwrap());
    let (remote_missions, remote_counts) = cx.read(|cx| {
        let mut owned: Vec<_> = Waiting::get(cx)
            .entries()
            .filter(|e| e.scope.as_ref() == Some(&remote))
            .map(|e| missions(e, cx))
            .collect();
        owned.sort();
        (owned, session_wait_counts(&remote, cx))
    });
    let mut expected = vec![
        vec![(ws.clone(), mission.clone())],
        vec![(ws.clone(), MAIN.into())],
    ];
    expected.sort();
    assert_eq!(remote_missions, expected);
    assert_eq!(remote_counts.get(&mission), Some(&1));
    assert_eq!(remote_counts.get(MAIN), Some(&1));
    cx.update(|cx| clear_scope(&remote, cx));
}
