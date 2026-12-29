//! Fix on `fake_claude`: the brief's last line is the Fix session's script.

use detached_core::council::fix;
use detached_core::council::track::{self, Fate, Mark, Track};

use gpui::App;

use super::*;
use crate::calls::{FindingRef, FixAction, Scope};
use crate::council::fixes::{self, Fix, Phase as FixPhase};
use crate::resource::Interest;
use crate::session::{Item, Session};
use crate::workspace::Workspace;
use crate::{wait_on, wait_until};

fn ids(p: &Entity<Council>, cx: &mut TestAppContext) -> [String; 3] {
    p.read_with(cx, |p, _| [p.repo.clone(), p.task.clone(), p.run.clone()])
}

fn wait<T: 'static>(t: gpui::Task<T>, cx: &mut TestAppContext) -> T {
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(t)
}

/// Fixes `id` of the run with the brief the owner saw and the fake's script, until its re-check
/// ends; its session stays readable.
fn fixed(
    p: &Entity<Council>,
    id: &str,
    script: &str,
    cx: &mut TestAppContext,
) -> (Entity<Fix>, Entity<Session>) {
    let [repo, task, run] = ids(p, cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    let ids = [&*repo, &task, &run, id];
    let (pv, brief) = wait(cx.read(|cx| scope.preview_fix(cx, ids.into())), cx).unwrap();
    assert!(pv.trust.trusted);
    let brief = format!("{brief}\nfake: {script}");
    let action = FixAction::Start {
        preview: Box::new(pv),
        brief,
    };
    wait(cx.read(|cx| scope.fix_action(cx, ids.into(), action)), cx).unwrap();
    let fx = cx
        .read(|cx| fixes::find_in(scope.id(), &ids.into(), cx))
        .unwrap();
    wait_for(cx, LONG, |cx| fx.read(cx).session.is_some());
    let session = fx.read_with(cx, |f, _| f.session.clone().unwrap());
    wait_for(cx, LONG, |cx| {
        matches!(fx.read(cx).phase, FixPhase::Ended(_) | FixPhase::Failed(_))
    });
    let re = p
        .read_with(cx, |p, _| p.state.fixes[id].recheck.clone())
        .unwrap();
    let re = cx
        .update(|cx| live::find(cx, &repo, &fix_task(p, id, cx), &re))
        .unwrap();
    ended(&re, cx);
    assert_eq!(
        fx.read_with(cx, |f, _| f.phase.clone()),
        FixPhase::Ended("Its re-check ended".into())
    );
    (fx, session)
}

/// The findings of the repo's runs whose Fix passed its re-check.
fn ready(f: &Fixture) -> std::collections::BTreeSet<String> {
    let repo = Path::new(&f.repo);
    let mut all = std::collections::BTreeMap::new();
    for (task, run, dir) in detached_core::council::run::records(&f.core, repo).unwrap() {
        all.insert((task, run), State::replay(&record::read(&dir).unwrap()));
    }
    fix::ready(&f.core.env(), repo, &all)
}

fn fix_task(p: &Entity<Council>, id: &str, cx: &App) -> String {
    detached_core::council::run::task(&p.read(cx).state.fixes[id].branch)
}

fn tracked(f: &Fixture) -> Track {
    let repo = Path::new(&f.repo);
    let rounds = track::rounds(&f.core, repo, "feat").unwrap();
    let refs: Vec<(&str, &State)> = rounds.iter().map(|(r, s)| (r.as_str(), s)).collect();
    track::track(&refs, &ready(f))
}

fn on_feat(f: &Fixture, args: &[&[&str]]) {
    git(f, &["switch", "-q", "feat"]);
    for a in args {
        git(f, a);
    }
    git(f, &["switch", "-q", "main"]);
}

/// The repo's rounds once `ok` holds of them.
fn rounds_when(
    f: &Fixture,
    cx: &mut TestAppContext,
    ok: impl Fn(&super::super::Rounds) -> bool,
) -> Interest<super::super::Rounds> {
    let repo = f.repo.clone();
    let i = cx.update(|cx| Interest::new(super::super::rounds(cx, &repo), cx));
    wait_for(cx, LONG, |cx| {
        i.loaded(cx).and_then(|r| r.value.as_ref()).is_some_and(&ok)
    });
    i
}

#[gpui::test]
fn a_fix_commits_on_its_own_branch_passes_its_recheck_and_stays_fix_ready_until_its_lines_change(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    f.list(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    mode(&f, "recheck", &["find", "verify", "gate"], &["bugs"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(&f, "bugs", &format!("fake: {}", done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    ended(&p, cx);
    let [repo, task, run] = ids(&p, cx);
    let head = git(&f, &["rev-parse", "feat"]).trim().to_string();

    // The re-check seats f1 too, which now finds nothing.
    role(&f, "f1", &format!("fake: {}", done()));
    let (fx, session) = fixed(&p, "f1-1", "model;write a.txt let x = 2;commit fix x", cx);
    let said = session.read_with(cx, |s, _| {
        assert!(!s.items.iter().any(|i| matches!(i, Item::Ask { .. })));
        s.items
            .iter()
            .filter_map(|i| match i {
                Item::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect::<String>()
    });
    assert!(
        said.contains("bypassPermissions") && said.contains("commit true"),
        "{said}"
    );
    let fixing = p.read_with(cx, |p, _| p.state.fixes["f1-1"].clone());
    assert_eq!(fixing.branch, format!("detached-fix/{run}/f1-1"));
    assert_eq!(fixing.base, head);
    let env = f.core.env();
    let log = fix::commits(&env, Path::new(&repo), &head, &fixing.branch).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0][2], "fix x");
    assert_eq!(
        git(&f, &["rev-parse", "feat"]).trim(),
        head,
        "the subject is untouched"
    );

    // The re-check: impl's role and the one that raised it, on the Fix's commits alone.
    let check = fixing.recheck.clone().unwrap();
    let dir = record_dir(
        &f,
        &detached_core::council::run::task(&fixing.branch),
        &check,
    );
    let rechecked = State::replay(&record::read(&dir).unwrap());
    let started = rechecked.started.as_ref().unwrap();
    let roles: Vec<&str> = started.seats.iter().map(|s| s.role.as_str()).collect();
    assert_eq!(
        (started.mode.as_str(), roles),
        ("recheck", vec!["bugs", "f1"])
    );
    assert_eq!(started.subject.base_sha, head);
    assert_eq!(started.subject.head_sha, log[0][0]);
    assert_eq!(
        rechecked.ended,
        Some(End::Done {
            gate: Some(Gate::Ship)
        })
    );
    let k = tracked(&f);
    assert_eq!(k.threads[0].fate, Fate::FixReady);
    assert_eq!(k.gating().count(), 1, "fix ready gates the loop");
    let indexed = |cx: &App| {
        use crate::waiting::{Kind, Waiting};
        Waiting::get(cx).entries().any(|entry| {
            entry.repo == repo
                && matches!(&entry.kind, Kind::Fix { finding, .. } if finding == "f1-1")
        })
    };
    wait_for(cx, LONG, indexed);
    drop(fx);

    let mut client = cx.new_app();
    let _local = crate::boot(&mut client);
    let workspace = cx.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote = cx.read(|server| {
        client.update(|cx| {
            crate::remote::Remote::loopback("home".into(), workspace.clone(), server, cx)
        })
    });
    wait_for(&mut client, LONG, |cx| {
        remote.read(cx).state() == &crate::remote::LinkState::Online
    });
    let scope = client.read(|cx| remote.read(cx).scope().clone());
    let id = FindingRef::from([&*repo, &task, &run, "f1-1"]);
    let review = |cx: &App| {
        crate::waiting::Waiting::get(cx)
            .entries()
            .find_map(|entry| match &entry.kind {
                crate::waiting::Kind::Fix {
                    finding, review, ..
                } if finding == "f1-1" => Some(review.clone()),
                _ => None,
            })
    };
    wait_for(&mut client, LONG, |cx| review(cx).is_some());
    assert_eq!(cx.read(review), client.read(review));
    let lock = f.core.locks.get(Path::new(&repo));
    let guard = lock.lock().unwrap();
    let discard = |cx: &App| {
        scope.fix_action(
            cx,
            id.clone(),
            FixAction::Discard {
                branch: fixing.branch.clone(),
            },
        )
    };
    let pending = client.read(discard);
    let client_op = |cx: &App| {
        crate::activity::Activity::global(cx)
            .read(cx)
            .host_ops(scope.id())
            .and_then(|(_, ops)| ops.iter().find(|op| op.label == "Discard the Fix"))
            .cloned()
    };
    wait_for(&mut client, LONG, |cx| client_op(cx).is_some());
    let host_op = cx.read(|cx| {
        crate::activity::Activity::global(cx)
            .read(cx)
            .ops_in(&crate::calls::ScopeId::local(workspace))
            .next()
            .cloned()
    });
    assert_eq!(client.read(client_op), host_op);
    let duplicate = client.read(discard);
    assert!(
        wait(duplicate, &mut client)
            .unwrap_err()
            .to_string()
            .contains("already working")
    );
    drop(guard);
    wait(pending, &mut client).unwrap();
    wait_for(&mut client, LONG, |cx| {
        review(cx).is_none() && client_op(cx).is_none()
    });
    wait_for(cx, LONG, |cx| !indexed(cx));
    assert!(!Path::new(&fixing.tree).exists());
    assert_eq!(
        git(&f, &["rev-parse", &fixing.branch]).trim(),
        log[0][0],
        "discard keeps the branch"
    );

    // A head move that leaves the range alone: re-check due, nothing starts, still fix ready.
    let runs = cx.update(|cx| live::all(cx).len());
    std::fs::write(Path::new(&f.repo).join("c.txt"), "c\n").unwrap();
    on_feat(&f, &[&["add", "c.txt"], &["commit", "-qm", "c"]]);
    rounds_when(&f, cx, |r| r.tasks.get("feat").is_some_and(|t| t.due));
    assert_eq!(
        cx.update(|cx| live::all(cx).len()),
        runs,
        "a head move starts nothing"
    );
    ended(&start(&f, "gate", cx), cx);
    let k = tracked(&f);
    assert_eq!(k.threads[0].marks[1], Some(Mark::NotRaised));
    assert_eq!(k.threads[0].fate, Fate::FixReady);
    assert!(!k.stops(), "fix ready still gates");

    // The owner squashes the Fix onto the subject: its lines changed, the re-check does not
    // raise it, and it is fixed.
    on_feat(
        &f,
        &[
            &["merge", "-q", "--squash", &fixing.branch],
            &["commit", "-qm", "squashed"],
        ],
    );
    rounds_when(&f, cx, |r| r.tasks.get("feat").is_some_and(|t| t.due));
    assert_eq!(cx.update(|cx| live::all(cx).len()), runs + 1);
    ended(&start(&f, "gate", cx), cx);
    let k = tracked(&f);
    assert_eq!(k.threads[0].marks[2], Some(Mark::Fixed));
    assert_eq!(k.threads[0].fate, Fate::Fixed);
    assert!(k.stops());
}

#[gpui::test]
fn two_findings_are_fixed_in_parallel_and_one_is_merged(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    let b = {
        let args = json!({"severity": "major", "class": "correctness", "title": "b is b",
            "body": "b", "file": "b.txt", "line": 1, "quote": "b", "lenses": ["bugs"]});
        format!("act {}", json!({"action": "report_finding", "args": args}))
    };
    std::fs::write(Path::new(&f.repo).join("b.txt"), "b\n").unwrap();
    on_feat(&f, &[&["add", "b.txt"], &["commit", "-qm", "b"]]);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    mode(&f, "recheck", &["find", "verify", "gate"], &["bugs"]);
    role(
        &f,
        "f1",
        &format!("fake: {};{b};{}", finding(1, LINE), done()),
    );
    role(&f, "bugs", &format!("fake: {}", done()));
    let confirm = |id: &str| {
        let args = json!({"finding": id, "verdict": "confirmed", "quote": "b"});
        format!("act {}", json!({"action": "report_verdict", "args": args}))
    };
    role(
        &f,
        "verifier",
        &format!(
            "fake: {};{};{}",
            verdict("f1-1", "confirmed"),
            confirm("f1-2"),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    ended(&p, cx);
    role(&f, "f1", &format!("fake: {}", done()));
    let [repo, task, run] = ids(&p, cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    let first = FindingRef::from([&*repo, &task, &run, "f1-1"]);
    let (stale, brief) = wait(cx.read(|cx| scope.preview_fix(cx, first.clone())), cx).unwrap();
    on_feat(&f, &[&["commit", "--allow-empty", "-qm", "moved"]]);
    let outdated = cx.read(|cx| {
        scope.fix_action(
            cx,
            first.clone(),
            FixAction::Start {
                preview: Box::new(stale),
                brief,
            },
        )
    });
    assert!(
        wait(outdated, cx)
            .unwrap_err()
            .to_string()
            .contains("moved since")
    );
    let mut started = vec![];
    for (id, script) in [
        ("f1-1", "wait go;write a.txt let x = 2;commit fix a"),
        ("f1-2", "wait go;write b.txt c;commit fix b"),
    ] {
        let id = FindingRef::from([&*repo, &task, &run, id]);
        let (pv, brief) = wait(cx.read(|cx| scope.preview_fix(cx, id.clone())), cx).unwrap();
        let brief = format!("{brief}\nfake: {script}");
        let action = FixAction::Start {
            preview: Box::new(pv),
            brief,
        };
        wait(cx.read(|cx| scope.fix_action(cx, id.clone(), action)), cx).unwrap();
        started.push(cx.read(|cx| fixes::find_in(scope.id(), &id, cx)).unwrap());
    }
    let phases = |cx: &App| {
        started
            .iter()
            .map(|fx| fx.read(cx).phase.clone())
            .collect::<Vec<_>>()
    };
    // Both turns wait for `go`, so the two Fixes work at once.
    wait_on(cx, LONG, phases, |p| {
        p.iter().all(|p| *p == FixPhase::Working)
    });
    let session = started[0].read_with(cx, |fix, _| fix.session.clone().unwrap());
    assert_eq!(woke::<fixes::Fixes>(&session, cx), [true, false]);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let end = |p: &FixPhase| matches!(p, FixPhase::Ended(_) | FixPhase::Failed(_));
    let phases = wait_on(cx, LONG, phases, |p| p.iter().all(end));
    let ended = FixPhase::Ended("Its re-check ended".into());
    assert_eq!(phases, [ended.clone(), ended]);
    let ready = ready(&f);
    assert!(ready.contains(&format!("{run}/f1-1")) && ready.contains(&format!("{run}/f1-2")));
    let fixes = p.read_with(cx, |p, _| p.state.fixes.clone());
    let merge = |id: &str, cx: &mut TestAppContext| {
        let branch = fixes[id].branch.clone();
        let head = git(&f, &["rev-parse", &branch]).trim().to_owned();
        let ids = [&*repo, &task, &run, id];
        wait(
            cx.read(|cx| {
                scope.fix_action(
                    cx,
                    ids.into(),
                    FixAction::Merge {
                        branch,
                        head,
                        force: false,
                    },
                )
            }),
            cx,
        )
    };
    merge("f1-1", cx).unwrap();
    assert_eq!(
        git(&f, &["rev-parse", "feat"]),
        git(&f, &["rev-parse", &fixes["f1-1"].branch])
    );
    assert!(p.read_with(cx, |p, _| p.state.fixes["f1-1"].merged));
    let e = merge("f1-2", cx).unwrap_err().to_string();
    assert!(e.contains("not a fast-forward"), "{e}");
}

#[gpui::test]
fn a_recheck_that_raises_the_finding_again_or_blocks_leaves_it_open(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    mode(&f, "recheck", &["find", "verify", "gate"], &["bugs"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(&f, "bugs", &format!("fake: {}", done()));
    let verify = format!(
        "fake: {};{};{}",
        verdict("f1-1", "confirmed"),
        verdict("bugs-1", "confirmed"),
        done()
    );
    role(&f, "verifier", &verify);
    let p = start(&f, "review", cx);
    ended(&p, cx);
    let [repo, task, run] = ids(&p, cx);

    // A minor at the finding's lines: the gate ships, but the re-check raised it there.
    let minor = json!({"action": "report_finding", "args": {"severity": "minor",
        "class": "correctness", "title": "still one", "body": "b", "file": "a.txt", "line": 1,
        "quote": LINE, "lenses": ["bugs"]}});
    role(&f, "f1", &format!("fake: act {minor};{}", done()));
    fixed(&p, "f1-1", "write b.txt b;commit fix elsewhere", cx);
    let check = p.read_with(cx, |p, _| p.state.fixes["f1-1"].clone());
    let dir = record_dir(
        &f,
        &detached_core::council::run::task(&check.branch),
        check.recheck.as_ref().unwrap(),
    );
    let s = State::replay(&record::read(&dir).unwrap());
    assert_eq!(
        s.ended,
        Some(End::Done {
            gate: Some(Gate::Ship)
        })
    );
    assert!(ready(&f).is_empty());
    assert_eq!(tracked(&f).threads[0].fate, Fate::Open);

    // A major elsewhere in its commits: nothing near the lines, but the gate blocks.
    role(&f, "f1", &format!("fake: {}", done()));
    let major = json!({"action": "report_finding", "args": {"severity": "major",
        "class": "correctness", "title": "b breaks", "body": "b", "file": "b.txt", "line": 1,
        "quote": "b", "lenses": ["bugs"]}});
    role(&f, "bugs", &format!("fake: act {major};{}", done()));
    let ids = [&*repo, &task, &run, "f1-1"];
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    wait(
        cx.read(|cx| {
            scope.fix_action(
                cx,
                ids.into(),
                FixAction::Recheck {
                    branch: check.branch.clone(),
                },
            )
        }),
        cx,
    )
    .unwrap();
    let again = wait_on(
        cx,
        LONG,
        |cx| {
            let run = p.read(cx).state.fixes.get("f1-1")?.recheck.as_ref()?;
            (Some(run) != check.recheck.as_ref())
                .then(|| live::find(cx, &repo, &fix_task(&p, "f1-1", cx), run))
                .flatten()
        },
        Option::is_some,
    )
    .unwrap();
    let s = ended(&again, cx);
    assert_eq!(
        s.ended,
        Some(End::Done {
            gate: Some(Gate::Block)
        })
    );
    assert!(ready(&f).is_empty());
    assert_eq!(tracked(&f).threads[0].fate, Fate::Open);

    // Merge refuses an unpassed Fix unless forced.
    let merge = |force: bool, cx: &mut TestAppContext| {
        let branch = check.branch.clone();
        let head = git(&f, &["rev-parse", &branch]).trim().to_owned();
        wait(
            cx.read(|cx| {
                scope.fix_action(
                    cx,
                    ids.into(),
                    FixAction::Merge {
                        branch,
                        head,
                        force,
                    },
                )
            }),
            cx,
        )
    };
    let e = merge(false, cx).unwrap_err().to_string();
    assert!(e.contains("not passed its re-check"), "{e}");
    assert!(!p.read_with(cx, |p, _| p.state.fixes["f1-1"].merged));
    merge(true, cx).unwrap();
    assert_eq!(
        git(&f, &["rev-parse", "feat"]),
        git(&f, &["rev-parse", &check.branch])
    );
}

#[gpui::test]
fn failed_fix_recording_deletes_the_branch_and_worktree(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    ended(&p, cx);
    let [repo, task, run] = ids(&p, cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    let id = FindingRef::from([&*repo, &task, &run, "f1-1"]);
    let (pv, brief) = wait(cx.read(|cx| scope.preview_fix(cx, id.clone())), cx).unwrap();

    p.update(cx, |p, _| p.clear_record());
    let action = FixAction::Start {
        preview: Box::new(pv),
        brief,
    };
    let err = wait(cx.read(|cx| scope.fix_action(cx, id, action)), cx).unwrap_err();
    assert!(err.to_string().contains("unavailable"), "{err}");
    assert!(
        git(&f, &["branch", "--list", "detached-fix/*"])
            .trim()
            .is_empty(),
        "failed Fix recording must not leave its branch behind"
    );
}

#[gpui::test]
fn a_failed_transcript_pointer_write_leaves_a_quiet_row(cx: &mut TestAppContext) {
    let _dir = crate::boot(cx);
    let temp = tempfile::tempdir().unwrap();
    let ok_path = temp.path().join("f1");
    cx.update(|cx| live::write_pointer(ok_path.clone(), "f1".into(), "sess-1\n".into(), cx));
    crate::wait_until(cx, |_| ok_path.exists());
    assert_eq!(std::fs::read_to_string(&ok_path).unwrap(), "sess-1\n");

    let missing = temp.path().join("missing").join("f1");
    cx.update(|cx| live::write_pointer(missing, "f1".into(), "sess-1\n".into(), cx));
    crate::wait_until(cx, |cx| crate::activity::quiet(cx, "transcript pointer"));
}

#[gpui::test]
fn a_finding_is_fixed_by_the_agent_of_new_missions(cx: &mut TestAppContext) {
    let f = boot(cx);
    f.list(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let confirms = format!("fake: {};{}", verdict("f1-1", "confirmed"), done());
    role(&f, "verifier", &confirms);
    let p = start(&f, "review", cx);
    ended(&p, cx);
    let [repo, task, run] = ids(&p, cx);
    let ids = [&*repo, &task, &run, "f1-1"];
    let turn = |codex: bool, cx: &mut TestAppContext| {
        let fake = detached_core::testutil::codex::fake().display().to_string();
        let on = |c: &mut Config| {
            (c.claude, c.codex) = (false, codex);
            c.cli.insert(CODEX.id.into(), fake);
        };
        f.core.change_block(BLOCK, on).unwrap();
        cx.update(crate::settings::refresh);
        wait_until(cx, |cx| {
            crate::chat::default_provider_in(Workspace::get(cx).local_id(), cx).is_some() == codex
        });
    };
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    let begin = |cx: &mut TestAppContext| {
        let (pv, brief) = wait(cx.read(|cx| scope.preview_fix(cx, ids.into())), cx).unwrap();
        let action = FixAction::Start {
            preview: Box::new(pv),
            brief,
        };
        wait(cx.read(|cx| scope.fix_action(cx, ids.into(), action)), cx).unwrap();
        cx.read(|cx| fixes::find_in(scope.id(), &ids.into(), cx))
            .unwrap()
    };
    turn(false, cx);
    let fix = begin(cx);
    wait_for(cx, LONG, |cx| {
        matches!(fix.read(cx).phase, FixPhase::Failed(_))
    });
    let phase = fix.read_with(cx, |f, _| f.phase.clone());
    assert_eq!(
        phase,
        FixPhase::Failed("Turn an agent on in Installed agents".into())
    );
    let branch = p.read_with(cx, |p, _| p.state.fixes["f1-1"].branch.clone());
    let gone = FixAction::Discard { branch };
    wait(cx.read(|cx| scope.fix_action(cx, ids.into(), gone)), cx).unwrap();
    turn(true, cx);
    let fix = begin(cx);
    wait_for(cx, LONG, |cx| fix.read(cx).session.is_some());
    let by = fix.read_with(cx, |f, cx| {
        f.session.as_ref().unwrap().read(cx).spec.provider.id
    });
    assert_eq!(by, CODEX.id);
}

#[gpui::test]
fn a_fix_fails_when_its_prompt_does_not_reach_the_agent(cx: &mut TestAppContext) {
    let f = boot(cx);
    f.list(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    ended(&p, cx);
    let [repo, task, run] = ids(&p, cx);
    let scope = cx.read(|cx| Scope::local(Workspace::get(cx).local_id().workspace.clone()));
    let ids = [&*repo, &task, &run, "f1-1"];
    let (pv, brief) = wait(cx.read(|cx| scope.preview_fix(cx, ids.into())), cx).unwrap();
    let action = FixAction::Start {
        preview: Box::new(pv),
        brief: format!("{brief}\nfake: wait go;write a.txt x;commit fix"),
    };
    wait(cx.read(|cx| scope.fix_action(cx, ids.into(), action)), cx).unwrap();
    let fx = cx
        .read(|cx| fixes::find_in(scope.id(), &ids.into(), cx))
        .unwrap();
    wait_for(cx, LONG, |cx| {
        let fx = fx.read(cx);
        fx.phase == FixPhase::Working
            && fx
                .session
                .as_ref()
                .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
    });
    let session = fx.read_with(cx, |f, _| f.session.clone().unwrap());
    session.update(cx, |s, cx| {
        s.state = crate::session::State::Idle;
        s.fail("The prompt did not reach the agent: closed".into());
        cx.notify();
    });
    wait_for(cx, LONG, |cx| {
        matches!(fx.read(cx).phase, FixPhase::Failed(_))
    });
    let FixPhase::Failed(why) = fx.read_with(cx, |f, _| f.phase.clone()) else {
        unreachable!()
    };
    assert!(
        why.contains("The prompt did not reach the agent: closed"),
        "{why}"
    );
}
