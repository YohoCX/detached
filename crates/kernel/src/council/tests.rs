//! Live councils on `fake_claude`: each role's file carries its participants' script.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use detached_core::adapters::{BLOCK, CLAUDE, CODEX, Config};
use detached_core::council::marks::{self, Mark};
use detached_core::council::mode::Stage;
use detached_core::council::record::{self, End, Gate, State, Status};
use detached_core::council::run::Start;
use detached_core::git::runner::{Kind, out};
use gpui::{Entity, TestAppContext};
use serde_json::json;

use super::live::{self, Council, Phase};
use crate::calls::{Reply, WorksetReply};
use crate::session::tests::{Fixture, boot_on};
use crate::session::{Item, Session};
use crate::{clock, wait_for};

mod debate;
mod fixes;
mod health;
mod launch;
mod modes;
mod real;
mod triage;
mod who;

const LONG: Duration = Duration::from_secs(90);
const LINE: &str = "let x = 1";

fn boot(cx: &mut TestAppContext) -> Fixture {
    static REPO: std::sync::OnceLock<detached_core::git::testutil::Template> =
        std::sync::OnceLock::new();
    let tpl = REPO.get_or_init(|| {
        detached_core::git::testutil::Sandbox::template("council-repo", |sb| {
            let repo = sb.dir.path().join("repo");
            std::fs::create_dir_all(&repo).unwrap();
            sb.git(&repo, &["init", "-q"]);
            sb.commit(&repo, "README.md", "hi\n", "init");
            sb.git(&repo, &["switch", "-qc", "feat"]);
            std::fs::write(repo.join("a.txt"), format!("{LINE}\n")).unwrap();
            std::fs::write(repo.join(".gitignore"), "cache/\n").unwrap();
            sb.git(&repo, &["add", "-A"]);
            sb.git(&repo, &["commit", "-qm", "feat"]);
            sb.git(&repo, &["switch", "-q", "main"]);
        })
    });
    let cli = detached_core::testutil::claude::fake();
    let f = boot_on(cx, &cli, &[], &CLAUDE, |core| {
        core.change_block(BLOCK, |c: &mut Config| c.codex = false)
            .unwrap();
    });
    let repo = Path::new(&f.repo);
    std::fs::remove_dir_all(repo).unwrap();
    detached_core::git::testutil::Sandbox::copy_tree(&tpl.path().join("repo"), repo);
    cx.update(|cx| live::set_reach(cx, || true));
    f
}

/// Whether `G` woke when `s` began to write, and when it wrote one word more.
fn woke<G: gpui::Global>(s: &Entity<Session>, cx: &mut TestAppContext) -> [bool; 2] {
    let woken = Rc::new(Cell::new(false));
    let seen = woken.clone();
    let _watch = cx.update(|cx| cx.observe_global::<G>(move |_| seen.set(true)));
    ["It", " reads"].map(|word| {
        woken.set(false);
        s.update(cx, |s, cx| {
            match s.items.last_mut() {
                Some(Item::Text(was)) if word != "It" => was.push_str(word),
                _ => s.items.push(Item::Text(word.into())),
            }
            cx.notify();
        });
        woken.get()
    })
}

fn git(f: &Fixture, args: &[&str]) -> String {
    out(&f.core.env(), Path::new(&f.repo), args, Kind::Write).unwrap()
}

/// A personal mode file: its graph and its seats' roles, each on opus.
fn mode(f: &Fixture, name: &str, graph: &[&str], seats: &[&str]) {
    let seats: String = seats
        .iter()
        .map(|r| format!("[[seat]]\nrole = \"{r}\"\nmodel = \"opus\"\n"))
        .collect();
    let text = format!(
        "+++\ngraph = {graph:?}\nmerge = \"sonnet\"\nverifiers = [\"sonnet\", \"opus\"]\nblock = [\"critical\", \"major\"]\n{seats}+++\nReview it.\n"
    );
    let dir = f.core.config_dir.join("modes");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.md")), text).unwrap();
}

/// A personal role file whose text is the fake's script.
fn role(f: &Fixture, name: &str, script: &str) {
    let dir = f.core.config_dir.join("roles");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(format!("{name}.md")),
        format!("+++\nlenses = [\"{name}\"]\n+++\n{script}\n"),
    )
    .unwrap();
}

fn finding(id_line: u32, quote: &str) -> String {
    let args = json!({"severity": "major", "class": "correctness", "title": "x is one", "body": "b",
        "file": "a.txt", "line": id_line, "quote": quote, "lenses": ["bugs"]});
    format!("act {}", json!({"action": "report_finding", "args": args}))
}

fn done() -> String {
    format!(
        "act {}",
        json!({"action": "done", "args": {"nothing_found": false}})
    )
}

fn verdict(id: &str, v: &str) -> String {
    format!(
        "act {}",
        json!({"action": "report_verdict", "args": {"finding": id, "verdict": v, "quote": LINE}})
    )
}

fn trust(f: &Fixture) {
    trust_repos(f, &[f.repo.as_str()]);
}

fn trust_repos(f: &Fixture, repos: &[&str]) {
    let p = marks::Council {
        repos: repos
            .iter()
            .map(|r| Mark {
                name: (*r).into(),
                ..Mark::default()
            })
            .collect(),
        ..marks::Council::default()
    };
    f.core.set_block(marks::BLOCK, p).unwrap();
}

fn start(f: &Fixture, mode: &str, cx: &mut TestAppContext) -> Entity<Council> {
    start_with(f, mode, None, cx)
}

fn start_with(
    f: &Fixture,
    mode: &str,
    budget: Option<u64>,
    cx: &mut TestAppContext,
) -> Entity<Council> {
    run(f, mode, budget, false, cx)
}

fn run(
    f: &Fixture,
    mode: &str,
    budget: Option<u64>,
    codex: bool,
    cx: &mut TestAppContext,
) -> Entity<Council> {
    let s = Start {
        repo: f.repo.clone(),
        branch: "feat".into(),
        remote: false,
        base: "main".into(),
        mode: mode.into(),
        untrusted: false,
        budget,
        codex,
        roles: vec![],
        over: Default::default(),
        head: None,
        ..Default::default()
    };
    cx.update(|cx| live::start(s, cx))
}

/// Codex on, `fake_acp` its adapter and CLI.
fn codex(f: &Fixture) {
    let fake = detached_acp::testutil::fake();
    detached_acp::testutil::install_as(&f.core, CODEX.adapter().unwrap(), &fake, "2.6.0");
    let cli = detached_core::testutil::claude::fake();
    let config = Config {
        cli: [
            (CLAUDE.id.into(), cli.display().to_string()),
            (CODEX.id.into(), fake.display().to_string()),
        ]
        .into(),
        codex: true,
        codex_acp: true,
        ..Config::default()
    };
    f.core.set_block(BLOCK, config).unwrap();
}

fn ended(p: &Entity<Council>, cx: &mut TestAppContext) -> State {
    wait_for(cx, LONG, |cx| {
        matches!(p.read(cx).phase, Phase::Ended | Phase::Failed(_))
    });
    p.read_with(cx, |p, _| {
        assert_eq!(p.phase, Phase::Ended, "{:?}", p.state.notes);
        p.state.clone()
    })
}

/// The run's record as its file replays.
fn replayed(f: &Fixture, p: &Entity<Council>, cx: &mut TestAppContext) -> State {
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    State::replay(&record::read(&record_dir(f, &task, &run)).unwrap())
}

fn record_dir(f: &Fixture, task: &str, run: &str) -> std::path::PathBuf {
    let common = git(
        f,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    Path::new(common.trim())
        .join("detached/council")
        .join(task)
        .join(run)
}

#[gpui::test]
fn a_trusted_review_ends_with_one_verified_card_from_two_sources_and_leaves_no_tree(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "merge", "verify"], &["f1", "f2"]);
    let both = format!("fake: argv;{};{}", finding(1, LINE), done());
    role(&f, "f1", &both);
    role(&f, "f2", &both);
    let group = json!({"action": "report_group", "args": {"ids": ["f1-1", "f2-1"]}});
    role(&f, "merge", &format!("fake: act {group};{}", done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    assert_eq!(s.ended, Some(End::Done { gate: None }));
    assert_eq!(s.findings.len(), 2);
    let heads: Vec<_> = s.heads().collect();
    assert_eq!(heads.len(), 1);
    assert!(record::verified(heads[0]));
    assert_eq!(
        heads[0].verdict.as_ref().unwrap().1,
        "sonnet",
        "verified on another model"
    );
    assert_eq!(
        record::corroboration(&s.sources(&heads[0].id)),
        1,
        "two opus sources count once"
    );
    let run = s.run("t", "r");
    assert_eq!(run.findings.len(), 1);
    assert_eq!(run.findings[0].verdict.as_deref(), Some("confirmed"));
    let file = replayed(&f, &p, cx);
    assert_eq!(file.findings, s.findings);
    assert_eq!(file.ended, s.ended);
    let run = p.read_with(cx, |p, _| p.run.clone());
    assert!(!f.core.data_dir.join("trees/trusted").join(&run).exists());
    let branches = git(&f, &["branch", "--format=%(refname)"]);
    assert!(!branches.contains("detached-run"), "{branches}");
    // Finders ran in their own worktrees with no prompt, on the user's, project's and local settings.
    let started = s.participants.iter().find(|p| p.name == "f1").unwrap();
    assert_eq!(started.status, Status::Done);
}

#[gpui::test]
fn codex_verifies_claude_s_findings_on_a_trusted_subject(cx: &mut TestAppContext) {
    let f = boot(cx);
    codex(&f);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let verdict = format!("{};{}", verdict("f1-1", "confirmed"), done());
    role(
        &f,
        "verifier",
        &format!("fake: {verdict}\nacp: model;{verdict}"),
    );
    let p = run(&f, "review", None, true, cx);
    let s = ended(&p, cx);
    let limits = &s.started.as_ref().unwrap().limits;
    assert!(!limits.iter().any(|l| l.contains("Codex")), "{limits:?}");
    let head = s.heads().next().unwrap();
    assert!(record::verified(head), "{:?} {:?}", s.timeline, s.notes);
    assert_eq!(head.verdict.as_ref().unwrap().1, "codex");
    assert_eq!(record::corroboration(&s.sources(&head.id)), 1);
    let v = s
        .participants
        .iter()
        .find(|p| p.name == "verify-f1-1")
        .unwrap();
    assert_eq!(
        (v.model.as_str(), v.status, v.attempt),
        ("codex", Status::Done, 1)
    );
    assert!(!f.core.data_dir.join("private").exists(), "no MCP file");
}

#[cfg(unix)]
#[gpui::test]
fn on_a_subject_whose_settings_are_not_accepted_claude_stands_in_for_codex(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    codex(&f);
    git(&f, &["switch", "-q", "feat"]);
    let repo = Path::new(&f.repo);
    std::fs::create_dir_all(repo.join(".codex")).unwrap();
    std::fs::write(repo.join(".codex/config.toml"), "model = \"x\"\n").unwrap();
    git(&f, &["add", "-A"]);
    git(&f, &["commit", "-qm", "codex config"]);
    git(&f, &["switch", "-q", "main"]);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let verdict = format!("{};{}", verdict("f1-1", "confirmed"), done());
    role(&f, "verifier", &format!("fake: {verdict}\nacp: {verdict}"));
    let p = run(&f, "review", None, true, cx);
    let s = ended(&p, cx);
    let limits = &s.started.as_ref().unwrap().limits;
    assert!(
        limits
            .iter()
            .any(|l| l.starts_with("Codex does not run here: ")),
        "{limits:?}"
    );
    let head = s.heads().next().unwrap();
    assert_ne!(head.verdict.as_ref().unwrap().1, "codex");
}

/// Codex's profile is the shared tree's: every untrusted Codex participant sends the same deny
/// list, each with a temp dir of its own for its Codex home.
#[cfg(unix)]
#[gpui::test]
fn untrusted_codex_participants_share_one_deny_list(cx: &mut TestAppContext) {
    let f = boot(cx);
    codex(&f);
    let seats = "[[seat]]\nrole = \"c1\"\nmodel = \"\"\nprovider = \"codex\"\n\
                 [[seat]]\nrole = \"c2\"\nmodel = \"\"\nprovider = \"codex\"\n";
    let dir = f.core.config_dir.join("modes");
    std::fs::create_dir_all(&dir).unwrap();
    let text = format!("+++\ngraph = [\"find\"]\n{seats}+++\nReview it.\n");
    std::fs::write(dir.join("review.md"), text).unwrap();
    let script = format!("acp: {};{}", finding(1, LINE), done());
    role(&f, "c1", &script);
    role(&f, "c2", &script);
    let p = start(&f, "review", cx);
    let sandboxes = |cx: &gpui::App| {
        let live = &p.read(cx).live;
        let specs = live.iter().filter_map(|l| l.session.as_ref());
        specs
            .filter_map(|s| s.read(cx).spec.sandbox.clone())
            .collect::<Vec<_>>()
    };
    wait_for(cx, LONG, |cx| sandboxes(cx).len() == 2);
    let [a, b] = <[_; 2]>::try_from(cx.read(sandboxes)).unwrap();
    assert_eq!(a.deny_read, b.deny_read);
    assert_ne!(a.tmp, b.tmp);
    let s = ended(&p, cx);
    assert_eq!(s.findings.len(), 2, "{:?}", s.notes);
}

#[gpui::test]
fn a_gate_on_a_clean_branch_says_ship_and_one_with_a_verified_major_does_not(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "gate", &["find", "merge", "verify", "gate"], &["clean"]);
    let nothing = json!({"action": "done", "args": {"nothing_found": true}});
    role(&f, "clean", &format!("fake: act {nothing}"));
    let p = start(&f, "gate", cx);
    assert_eq!(
        ended(&p, cx).ended,
        Some(End::Done {
            gate: Some(Gate::Ship)
        })
    );
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let dir = record_dir(&f, &task, &run);
    let events = record::read(&dir).unwrap();
    assert!(matches!(
        events.last(),
        Some((_, record::Event::RunEnded(_)))
    ));
    let clean = events.iter().find_map(|(_, e)| match e {
        record::Event::TurnFinished {
            participant,
            attempt: 1,
            record,
        } if participant == "clean" => Some(record),
        _ => None,
    });
    let clean = clean.unwrap();
    assert_eq!(clean.metrics.model.as_deref(), Some("claude-opus-9"));
    assert_eq!(clean.metrics.tokens, Some((100, 10)));
    assert_eq!(clean.metrics.limit_share[0].percent, 0.);
    let replay = State::replay(&events);
    assert_eq!(
        replay.ended,
        Some(End::Done {
            gate: Some(Gate::Ship)
        })
    );
    let participant = replay
        .participants
        .iter()
        .find(|p| p.name == "clean")
        .unwrap();
    assert_eq!(participant.actual, clean.metrics.model);
    assert_eq!(participant.tokens, 110);

    role(
        &f,
        "clean",
        &format!("fake: {};{}", finding(1, LINE), done()),
    );
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("clean-1", "refined"), done()),
    );
    let p = start(&f, "gate", cx);
    assert_eq!(
        ended(&p, cx).ended,
        Some(End::Done {
            gate: Some(Gate::Block)
        })
    );
}

#[gpui::test]
fn a_quote_not_in_the_commit_is_unverified_and_never_reaches_a_verifier(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: {};{}", finding(1, "let y = 2"), done()),
    );
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    assert!(
        s.findings[0]
            .unverified
            .as_deref()
            .unwrap()
            .contains("not at a.txt:1")
    );
    assert!(!s.participants.iter().any(|p| p.stage == Stage::Verify));
}

#[gpui::test]
fn a_turn_without_done_fails_its_attempt_and_the_third_degrades_without_going_offline(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "gate", &["find", "gate"], &["talker", "fine"]);
    role(&f, "talker", "fake: say I looked and it is fine");
    role(&f, "fine", &format!("fake: {}", done()));
    let p = start(&f, "gate", cx);
    let s = ended(&p, cx);
    let talker = s.participants.iter().find(|p| p.name == "talker").unwrap();
    assert_eq!((talker.status, talker.attempt), (Status::Degraded, 3));
    assert!(
        talker.cause.contains("without a report"),
        "{}",
        talker.cause
    );
    let fine = s.participants.iter().find(|p| p.name == "fine").unwrap();
    assert_eq!(
        (fine.status, fine.attempt),
        (Status::Done, 1),
        "a peer's failures are not its own"
    );
    assert_eq!(
        s.ended,
        Some(End::Done {
            gate: Some(Gate::Incomplete)
        }),
        "a degraded run never reads clean"
    );
    assert!(s.paused.is_none());
    assert_eq!(s.reported(Stage::Find), (1, 2));
}

#[gpui::test]
fn a_crashed_participant_resumes_on_its_own_model_and_finishes(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: say before crash;die\nfake-resume: model;{}", done()),
    );
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    let f1 = &s.participants[0];
    assert_eq!((f1.status, f1.attempt), (Status::Done, 2));
    // The resumed turn said its model and mode in the CLI's transcript.
    let projects = f.dir.path().join("claude-config/projects");
    let said: String = walk(&projects)
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    assert!(
        said.lines()
            .any(|l| l.contains(r#""text":"before crash""#)
                && l.contains(r#""model":"claude-opus-9""#))
            && said.contains("opus bypassPermissions")
            && !said.contains("fallback"),
        "{said}"
    );
    let said = p.read_with(cx, |p, _| {
        p.state
            .timeline
            .iter()
            .any(|e| e.kind == "attempt" && e.text.contains("stopped unexpectedly"))
    });
    assert!(said, "{:?}", s.timeline);
}

#[gpui::test]
fn offline_pauses_without_spending_an_attempt_and_goes_on_when_the_probe_passes(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: first died die\nfake-resume: {}", done()),
    );
    cx.update(|cx| live::set_reach(cx, || false));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_some());
    p.read_with(cx, |p, _| {
        assert!(
            p.state
                .paused
                .as_deref()
                .unwrap()
                .starts_with("network unreachable since")
        );
        assert_eq!(p.live[0].attempt, 1);
    });
    cx.update(|cx| live::set_reach(cx, || true));
    cx.executor().advance_clock(Duration::from_secs(35));
    let s = ended(&p, cx);
    assert_eq!(s.participants[0].status, Status::Done);
}

#[gpui::test]
fn offline_probe_targets_the_failing_participants_provider(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex};

    let f = boot(cx);
    codex(&f);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(&f, "verifier", "acp: say no-done");

    let probed: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let seen = probed.clone();
    cx.update(|cx| {
        live::set_reach_for(cx, move |provider| {
            seen.lock().unwrap().push(provider.id);
            provider.id != CODEX.id
        });
    });

    let p = run(&f, "review", None, true, cx);
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_some());
    assert_eq!(*probed.lock().unwrap(), vec![CODEX.id]);

    let seen = probed.clone();
    cx.update(|cx| {
        live::set_reach_for(cx, move |provider| {
            seen.lock().unwrap().push(provider.id);
            true
        });
    });
    cx.executor().advance_clock(Duration::from_secs(35));
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_none());
    let _ = ended(&p, cx);
    let seen = probed.lock().unwrap().clone();
    assert!(seen.len() >= 2, "{seen:?}");
    assert!(seen.iter().all(|&id| id == CODEX.id), "{seen:?}");
}

#[gpui::test]
fn a_stalled_participant_retries_and_a_sleep_gap_does_not_stall_it(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: say stuck;first stuck hang\nfake-resume: {}", done()),
    );
    let p = start(&f, "review", cx);
    let running = |cx: &gpui::App| {
        let s = p.read(cx).live.first().and_then(|l| l.session.clone());
        // Its words come after its transcript, which the resume reads.
        let said = |s: &crate::session::Session| {
            s.items
                .iter()
                .any(|i| matches!(i, crate::session::Item::Text(_)))
        };
        s.is_some_and(|s| s.read(cx).state == crate::session::State::Running && said(s.read(cx)))
    };
    wait_for(cx, LONG, running);
    let session = p.read_with(cx, |p, _| p.live[0].session.clone().unwrap());
    assert_eq!(woke::<live::Councils>(&session, cx), [true, false]);
    cx.executor().advance_clock(Duration::from_secs(100));
    // The machine slept ten minutes: past the stall on the monotonic clock, unless the gap restarts it.
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(600)));
    cx.executor().advance_clock(Duration::from_secs(30));
    cx.run_until_parked();
    p.read_with(cx, |p, _| {
        assert_eq!(p.live[0].attempt, 1, "{:?}", p.state.timeline)
    });
    cx.executor().advance_clock(Duration::from_secs(130));
    let s = ended(&p, cx);
    assert_eq!(
        (s.participants[0].status, s.participants[0].attempt),
        (Status::Done, 2),
        "{:?}",
        s.timeline
    );
    assert!(
        s.timeline
            .iter()
            .any(|e| e.text.starts_with("Stalled: no update for 2 min"))
    );
}

#[gpui::test]
fn cancel_waits_for_running_and_retired_participants_before_teardown(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1", "f2"]);
    role(&f, "f1", &format!("fake: {};hang", finding(1, LINE)));
    role(&f, "f2", &format!("fake: hold;{}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.state.findings.len() == 1 && p.live[1].status == live::Status::Done
    });
    let session = p.read_with(cx, |p, _| p.live[0].session.clone().unwrap());
    p.update(cx, |p, cx| p.cancel(cx));
    let s = ended(&p, cx);
    assert_eq!(s.ended, Some(End::Cancelled));
    assert_eq!(s.findings.len(), 1);
    assert!(session.read_with(cx, |s, _| {
        matches!(s.state, crate::session::State::Ended(_))
    }));
    for entry in std::fs::read_dir(f.dir.path().join("claude-config")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "live")
            && let Ok(file) = std::fs::OpenOptions::new().write(true).open(&path)
        {
            assert!(file.try_lock().is_ok(), "CLI still running: {path:?}");
        }
    }
}

#[gpui::test]
fn a_chat_at_work_takes_no_place_of_a_council(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    let mut p = marks::load(&f.core);
    p.cap = Some(1);
    f.core.set_block(marks::BLOCK, p).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(1));
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let chat = cx.update(|cx| {
        crate::session::Session::open(
            detached_core::backend::Spec::new(&CLAUDE, &f.repo, detached_core::backend::Kind::Chat),
            None,
            cx,
        )
    });
    wait_for(cx, LONG, |cx| {
        chat.read(cx).state == crate::session::State::Idle
    });
    chat.update(cx, |s, cx| s.prompt("wait go".into(), cx));
    wait_for(cx, LONG, |cx| {
        chat.read(cx).state == crate::session::State::Running
    });
    let p = start(&f, "review", cx);
    assert_eq!(ended(&p, cx).participants[0].status, Status::Done);
    chat.read_with(cx, |s, _| {
        assert_eq!(s.state, crate::session::State::Running)
    });
}

#[cfg(unix)]
#[gpui::test]
fn a_council_and_the_tasks_of_missions_share_the_owner_s_limit(cx: &mut TestAppContext) {
    use detached_core::sessions::tasks::{self, Edit, State as TaskState};

    let f = boot(cx);
    let ((ws, session), _) = crate::session::tests::plan_room(&f, "true", cx);
    marks::change(&f.core, |c| c.cap = Some(1)).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(1));
    let add = |title: &str, script: &str, cx: &mut TestAppContext| {
        let mut edit = Edit::add(title.into(), TaskState::Next);
        edit.items[0].paths = Some(vec![format!("{title}.txt")]);
        let steps = format!("fake: write {title}.txt x;commit {title};{script}report-step Done");
        edit.items[0].brief = Some(steps);
        let scope = crate::calls::Scope::local(ws.clone());
        let done = cx.update(|cx| crate::workset::tasks::edit(cx, scope, session.clone(), edit));
        cx.foreground_executor().block_test(done).unwrap();
    };
    let task = |id: u32| {
        let list = tasks::list(&f.core, &ws, &session).unwrap();
        list.task(id).unwrap().clone()
    };
    add("one", "wait go;", cx);
    wait_for(cx, LONG, |_| task(1).by.is_some());
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: wait on;{}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).phase == Phase::Running);
    p.read_with(cx, |p, _| assert!(p.live[0].session.is_none()));
    let config = f.dir.path().join("claude-config");
    std::fs::write(config.join("go"), "").unwrap();
    wait_for(cx, LONG, |_| task(1).state == TaskState::Done);
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_for(cx, LONG, |cx| p.read(cx).live[0].session.is_some());
    add("two", "", cx);
    wait_for(cx, LONG, |_| {
        task(2).why.as_deref() == Some("Waits: 1 at work at once")
    });
    std::fs::write(config.join("on"), "").unwrap();
    assert_eq!(ended(&p, cx).participants[0].status, Status::Done);
    cx.executor().advance_clock(Duration::from_secs(20));
    wait_for(cx, LONG, |_| task(2).state == TaskState::Done);
}

#[gpui::test]
fn a_council_waiting_for_room_starts_when_another_council_ends(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    let mut p = marks::load(&f.core);
    p.cap = Some(1);
    f.core.set_block(marks::BLOCK, p).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(1));
    mode(&f, "first", &["find"], &["f1"]);
    mode(&f, "second", &["find"], &["f2"]);
    role(&f, "f1", &format!("fake: wait go;{}", done()));
    role(&f, "f2", &format!("fake: {}", done()));
    let a = start(&f, "first", cx);
    wait_for(cx, LONG, |cx| {
        (a.read(cx).live.first()).is_some_and(|l| l.session.is_some())
    });
    let b = start(&f, "second", cx);
    wait_for(cx, LONG, |cx| b.read(cx).phase == Phase::Running);
    b.read_with(cx, |b, _| assert!(b.live[0].session.is_none()));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    ended(&a, cx);
    assert_eq!(ended(&b, cx).participants[0].status, Status::Done);
}

#[gpui::test]
fn a_verifier_that_writes_the_pinned_tree_drops_the_stage_once_then_fails_verify(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    // The probe fails, so verifiers run without the sandbox, under the state check.
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        json!({"sandbox": "off"}).to_string(),
    )
    .unwrap();
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!(
            "fake: write cache/tool.log x;write junk.txt x;{};{}",
            verdict("f1-1", "confirmed"),
            done()
        ),
    );
    let p = start(&f, "gate", cx);
    wait_for(cx, LONG, |cx| {
        matches!(p.read(cx).phase, Phase::Ended | Phase::Failed(_))
    });
    let s = p.read_with(cx, |p, _| p.state.clone());
    assert_eq!(
        s.ended,
        Some(End::Failed {
            reason: "verify failed: a verifier changed the pinned tree again".into()
        })
    );
    assert!(s.notes.iter().any(|n| n.contains("verdicts are dropped")));
    assert!(
        s.started
            .unwrap()
            .limits
            .iter()
            .any(|l| l.contains("without the sandbox"))
    );
}

#[gpui::test]
fn a_verifier_s_ignored_cache_and_git_status_leave_the_state_check_quiet(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        json!({"sandbox": "off"}).to_string(),
    )
    .unwrap();
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!(
            "fake: write cache/tool.log x;wait go;{};{}",
            verdict("f1-1", "confirmed"),
            done()
        ),
    );
    let p = start(&f, "gate", cx);
    let verifying = |cx: &gpui::App| {
        let p = p.read(cx);
        let v = p.live.iter().find(|l| l.stage == Stage::Verify);
        v.and_then(|l| l.session.clone())
            .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
    };
    wait_for(cx, LONG, verifying);
    // While the verifier runs: a read-only status in its pinned tree, and a shared ref moved.
    let run = p.read_with(cx, |p, _| p.run.clone());
    let pinned = f
        .core
        .data_dir
        .join("trees/trusted")
        .join(run)
        .join("pinned");
    out(&f.core.env(), &pinned, &["status"], Kind::Write).unwrap();
    git(&f, &["branch", "moved-meanwhile"]);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    assert_eq!(
        ended(&p, cx).ended,
        Some(End::Done {
            gate: Some(Gate::Block)
        })
    );
}

#[gpui::test]
fn a_finder_with_changes_keeps_its_tree_and_branch_until_discarded(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: write b.txt work;{}", done()));
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    let (participant, branch, dirty) = s.kept[0].clone();
    assert_eq!((participant.as_str(), dirty), ("f1", true));
    assert!(git(&f, &["branch", "--format=%(refname:short)"]).contains(&branch));
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let tree = f
        .core
        .data_dir
        .join("trees/trusted")
        .join(&run)
        .join("finders/f1");
    assert!(tree.join("b.txt").exists(), "the tree with changes stays");
    let repo = f.repo.clone();
    let done = cx.update(|cx| live::discard(&repo, &task, &run, &branch, cx));
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(done).unwrap();
    assert!(!git(&f, &["branch", "--format=%(refname:short)"]).contains(&branch));
    assert!(!tree.exists());
    assert!(p.read_with(cx, |p, _| p.state.kept.is_empty()));
    assert!(replayed(&f, &p, cx).kept.is_empty());
}

#[gpui::test]
fn a_branch_named_detached_run_refuses_the_run(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    git(&f, &["branch", "detached-run"]);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| matches!(p.read(cx).phase, Phase::Failed(_)));
    let Phase::Failed(e) = p.read_with(cx, |p, _| p.phase.clone()) else {
        unreachable!()
    };
    assert!(e.contains("detached-run"), "{e}");
}

#[cfg(unix)]
#[gpui::test]
fn an_untrusted_review_reads_an_export_that_is_no_worktree_and_removes_it(cx: &mut TestAppContext) {
    let f = boot(cx);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: argv;env;{};{}", finding(1, LINE), done()),
    );
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        p.read(cx)
            .live
            .first()
            .and_then(|l| l.session.clone())
            .is_some_and(|s| s.read(cx).items.len() > 2)
    });
    let (cwd, said) = p.read_with(cx, |p, cx| {
        let s = p.live[0].session.as_ref().unwrap().read(cx);
        let text: String = s
            .items
            .iter()
            .filter_map(|i| match i {
                crate::session::Item::Text(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        (s.spec.repo.clone(), text)
    });
    assert!(
        cwd.starts_with(
            &detached_core::council::root::root(&f.core)
                .display()
                .to_string()
        ),
        "{cwd}"
    );
    assert!(
        said.contains("--setting-sources") && said.contains("CLAUDE_CODE_TMPDIR"),
        "{said}"
    );
    assert!(!git(&f, &["worktree", "list"]).contains("untrusted"));
    let s = ended(&p, cx);
    assert!(!s.started.as_ref().unwrap().trusted);
    assert!(record::verified(&s.findings[0]));
    assert!(!Path::new(&cwd).exists(), "the export goes with the run");
}

#[gpui::test]
fn the_read_scope_gives_a_participant_its_own_findings_and_a_verifier_its_one(
    cx: &mut TestAppContext,
) {
    use crate::host::{Identity, Scope};
    let f = boot(cx);
    trust(&f);
    f.list(cx);
    mode(&f, "review", &["find"], &["f1", "f2"]);
    role(
        &f,
        "f1",
        &format!("fake: {};wait go;{}", finding(1, LINE), done()),
    );
    role(&f, "f2", &format!("fake: {};{}", finding(1, LINE), done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.findings.len() == 2);
    let run = p.read_with(cx, |p, _| p.run.clone());
    let q = "{ councils { run findings { id } participants { name } } }";
    let query = |who: Identity, q: &str, cx: &mut TestAppContext| {
        let t = cx.update(|cx| crate::host::query(cx, &who, q));
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(t).unwrap()
    };
    let ask = |who: Identity, cx: &mut TestAppContext| query(who, q, cx);
    let scope = |participant: &str, finding: Option<&str>| Scope {
        run: run.clone(),
        participant: participant.into(),
        finding: finding.map(String::from),
    };
    let finder = Identity {
        repos: Some(vec![]),
        ..Identity::participant(&f.repo, scope("f1", None), &["report_finding", "done"])
    };
    let got = ask(finder, cx);
    assert_eq!(
        got["data"]["councils"][0]["findings"],
        json!([{"id": "f1-1"}]),
        "{got}"
    );
    assert_eq!(
        got["data"]["councils"][0]["participants"],
        json!([{"name": "f1"}])
    );
    let verifier = Identity::participant(
        &f.repo,
        scope("verify-f2-1", Some("f2-1")),
        &["report_verdict", "done"],
    );
    let got = ask(verifier.clone(), cx);
    assert_eq!(
        got["data"]["councils"][0]["findings"],
        json!([{"id": "f2-1"}])
    );
    let other = detached_core::host::Act::ReportVerdict(detached_core::host::Verdict {
        finding: "f1-1".into(),
        verdict: detached_core::host::Judged::Confirmed,
        quote: LINE.into(),
        body: None,
        same_as: None,
    });
    assert!(verifier.may(&other).unwrap_err().contains("f2-1"));
    let elsewhere = Identity::participant(
        &f.repo,
        Scope {
            run: "other".into(),
            ..scope("f1", None)
        },
        &[],
    );
    assert_eq!(ask(elsewhere, cx)["data"]["councils"], json!([]));
    let owner = ask(Identity::owner(), cx);
    assert_eq!(
        owner["data"]["councils"][0]["findings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let chat = |id: &str| Identity {
        session: Some(id.into()),
        ..Identity::of(detached_core::backend::Kind::Chat, &f.repo)
    };
    let runs = "{ councils { run } }";
    assert_eq!(query(chat("s1"), runs, cx)["data"]["councils"], json!([]));
    p.update(cx, |p, _| p.askers.push("s1".into()));
    let mine = json!([{"run": run}]);
    assert_eq!(query(chat("s1"), runs, cx)["data"]["councils"], mine);
    let one = format!("{{ councils(run: {run:?}) {{ run }} }}");
    assert_eq!(query(chat("s1"), &one, cx)["data"]["councils"], mine);
    let none = "{ councils(run: \"other\") { run } }";
    assert_eq!(query(chat("s1"), none, cx)["data"]["councils"], json!([]));
    let boss = detached_core::inbox::Dispatch {
        conductor: "s1".into(),
        checkout: f.repo.clone(),
        brief: "b".into(),
        ..Default::default()
    };
    let t = cx.update(|cx| crate::inbox::dispatch(cx, "w1".into(), boss));
    cx.foreground_executor().block_test(t).unwrap();
    assert_eq!(query(chat("w1"), runs, cx)["data"]["councils"], mine);
    assert_eq!(query(chat("w2"), runs, cx)["data"]["councils"], json!([]));
    // Non-owner identities without a session, or whose repo scope excludes the run, see none.
    let draft = Identity::of(detached_core::backend::Kind::Draft, &f.repo);
    assert_eq!(query(draft, runs, cx)["data"]["councils"], json!([]));
    let unnamed = Identity::of(detached_core::backend::Kind::Chat, &f.repo);
    assert_eq!(query(unnamed, runs, cx)["data"]["councils"], json!([]));
    let other_repos = Identity {
        repos: Some(vec![]),
        ..chat("s1")
    };
    assert_eq!(query(other_repos, runs, cx)["data"]["councils"], json!([]));
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    ended(&p, cx);
}

#[gpui::test]
fn a_rate_limit_backs_off_without_an_attempt_and_out_of_extra_usage_waits_for_you(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!(
            "fake: first limited fail 429 rate limit exceeded;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.paused.is_some());
    p.read_with(cx, |p, _| {
        assert_eq!(
            p.state.paused.as_deref(),
            Some("Rate limited: backing off 5 min")
        );
        assert_eq!(p.live[0].attempt, 1);
    });
    clock::pass(cx, Duration::from_secs(5 * 60 + 10));
    let s = ended(&p, cx);
    assert_eq!(
        (s.participants[0].status, s.participants[0].attempt),
        (Status::Done, 1)
    );

    role(
        &f,
        "f1",
        &format!(
            "fake: first spent out-of-usage;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.paused.is_some());
    assert!(p.read_with(cx, |p, _| {
        p.state
            .paused
            .clone()
            .unwrap()
            .contains("out of extra usage")
    }));
    clock::pass(cx, Duration::from_secs(3600));
    cx.run_until_parked();
    assert!(
        p.read_with(cx, |p, _| p.state.paused.is_some()),
        "it waits for you"
    );
    p.update(cx, |p, cx| p.resume(cx));
    assert_eq!(ended(&p, cx).participants[0].attempt, 1);
}

#[gpui::test]
fn a_rate_limit_with_a_reset_resumes_at_the_reported_time(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    let reset = record::now() / 1000 + 600;
    role(
        &f,
        "f1",
        &format!(
            "fake: first limited limited-until {reset};{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.paused.is_some());
    clock::pass(cx, Duration::from_secs(300));
    cx.run_until_parked();
    assert_eq!(
        p.read_with(cx, |p, _| p.state.paused.clone()).as_deref(),
        Some("Rate limited: waiting for the reset")
    );
    clock::pass(cx, Duration::from_secs(360));
    assert_eq!(ended(&p, cx).participants[0].attempt, 1);
}

#[gpui::test]
fn a_participant_without_quota_waits_for_the_reset_its_account_tells(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!(
            "fake: wait go;first limited fail Quota exceeded for this model;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    let window = detached_core::backend::Limit {
        name: "Month".into(),
        used: 100.,
        resets: Some(record::now() as u64 + 7_200_000),
        read_at: record::now() as u64,
        of: vec![],
        disabled: false,
    };
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        let live = &p.read(cx).live;
        let session = live.first().and_then(|l| l.session.as_ref());
        session.is_some_and(|s| s.read(cx).state == crate::session::State::Running)
    });
    let account = p.read_with(cx, |p, cx| {
        p.live[0].session.as_ref().unwrap().read(cx).account.clone()
    });
    detached_core::limits::record(&f.core, CLAUDE.id, account.as_ref(), &[window]).unwrap();
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let waits = |cx: &gpui::App| {
        p.read(cx).state.paused.as_deref() == Some("Rate limited: waiting for the reset")
    };
    wait_for(cx, LONG, waits);
    clock::pass(cx, Duration::from_secs(3600));
    cx.run_until_parked();
    assert!(cx.read(waits));
    assert_eq!(p.read_with(cx, |p, _| p.live[0].attempt), 1);
    clock::pass(cx, Duration::from_secs(3700));
    assert_eq!(ended(&p, cx).participants[0].status, Status::Done);
    let paused = |e: &&(i64, record::Event)| matches!(e.1, record::Event::Paused { .. });
    assert_eq!(
        p.read_with(cx, |p, _| p.events().iter().filter(paused).count()),
        1
    );
}

#[gpui::test]
fn a_participant_whose_commands_were_all_refused_and_who_found_nothing_has_failed(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1", "f2", "f3", "f4"]);
    let act = done();
    role(
        &f,
        "f1",
        &format!("fake: deny;{act}\nfake-resume: deny;{act}"),
    );
    // Asked again, it only says that it is done.
    role(&f, "f4", &format!("fake: deny;{act}\nfake-resume: {act}"));
    role(&f, "f2", &format!("fake: deny;{};{act}", finding(1, LINE)));
    role(&f, "f3", &format!("fake: deny;tools;{act}"));
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    let how = |name: &str| {
        let p = s.participants.iter().find(|p| p.name == name).unwrap();
        (p.status, p.cause.clone())
    };
    let why = "Every command it ran was refused.".to_string();
    assert_eq!(how("f1"), (Status::Degraded, why.clone()));
    assert_eq!(how("f4"), (Status::Degraded, why));
    assert_eq!(how("f2").0, Status::Done);
    assert_eq!(how("f3").0, Status::Done);
    assert_eq!(live::ended(&s), "Incomplete: not every reviewer reported");
}

#[gpui::test]
fn a_participant_s_agent_keeps_its_prompt_cache_for_five_minutes(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: env;wait go;{}", done()));
    let p = start(&f, "review", cx);
    let told = |cx: &gpui::App| {
        let live = &p.read(cx).live;
        let session = live.first().and_then(|l| l.session.as_ref())?;
        session.read(cx).items.iter().find_map(|i| match i {
            crate::session::Item::Text(t) if t.contains("PATH") => Some(t.clone()),
            _ => None,
        })
    };
    wait_for(cx, LONG, |cx| told(cx).is_some());
    let names = cx.read(told).unwrap();
    assert!(names.contains("FORCE_PROMPT_CACHING_5M"), "{names}");
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    ended(&p, cx);
}

#[gpui::test]
fn an_asker_hears_that_the_fixes_make_the_change_grow(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let confirmed = verdict("f1-1", "confirmed");
    role(&f, "verifier", &format!("fake: {confirmed};{}", done()));
    let mut told = vec![];
    for round in 1..=4 {
        if round == 4 {
            role(&f, "f1", &format!("fake: {}", done()));
        }
        let p = start(&f, "review", cx);
        ended(&p, cx);
        told.push(p.read_with(cx, |p, _| p.summary()));
        git(&f, &["switch", "-q", "feat"]);
        let text = format!("{LINE}\n{}", "more\n".repeat(round * 10));
        std::fs::write(Path::new(&f.repo).join("a.txt"), text).unwrap();
        git(&f, &["commit", "-qam", "fix"]);
        git(&f, &["switch", "-q", "main"]);
    }
    let grew = "The change grew with every round of fixes: 2, 12, 22 lines.";
    assert!(
        !told[1].contains("grew") && told[2].contains(grew) && !told[3].contains("grew"),
        "{told:?}"
    );
}

#[gpui::test]
fn a_council_where_nobody_reported_has_failed(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "gate"], &["f1"]);
    role(&f, "f1", "fake: say gone\nfake-resume: say gone");
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    assert_eq!(live::ended(&s), "Failed: no reviewer reported");
    let told = live::summary("r", "Review", &s, None, true);
    assert!(
        told.starts_with("Council r (Review): Failed: no reviewer reported."),
        "{told}"
    );
}

#[gpui::test]
fn a_run_left_without_an_end_closes_as_interrupted_and_its_trees_go(cx: &mut TestAppContext) {
    use detached_core::council::record::{Event, Record, Subject};
    use detached_core::council::tree;
    let f = boot(cx);
    let repo = Path::new(&f.repo);
    let head = git(&f, &["rev-parse", "feat"]).trim().to_string();
    let common = git(
        &f,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let r = Record::create(&Path::new(common.trim()).join("detached/council/feat/run1")).unwrap();
    let subject = Subject {
        repo: f.repo.clone(),
        branch: "feat".into(),
        remote: false,
        base: "main".into(),
        base_sha: head.clone(),
        head_sha: head.clone(),
        of: Default::default(),
    };
    let started = record::Started {
        subject,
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
        depth: Default::default(),
        lenses: vec![],
        session: None,
        who: Default::default(),
    };
    r.append(
        record::now(),
        &Event::Asker {
            session: "asker-int".into(),
        },
    )
    .unwrap();
    r.append(record::now(), &Event::RunStarted(Box::new(started)))
        .unwrap();
    let pinned = tree::pinned(&f.core, repo, "run1", &head).unwrap();
    let (work, branch) = tree::finder(&f.core, repo, "run1", "f1", &head).unwrap();
    std::fs::write(work.join("b.txt"), "left").unwrap();
    let done = cx.update(|cx| {
        let scope = crate::workspace::Workspace::get(cx).local_id().clone();
        live::close_in(scope, &f.repo, "feat", "run1", cx)
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(done).unwrap();
    let s = State::replay(&record::read(&r.dir).unwrap());
    assert_eq!(s.ended, Some(End::Interrupted));
    assert_eq!(s.kept, [("f1".to_string(), branch, true)]);
    assert!(!pinned.exists() && work.join("b.txt").exists());
    wait_for(cx, LONG, |cx| {
        crate::inbox::Messages::get(cx)
            .inbox("asker-int")
            .iter()
            .any(|m| m.id == "council:run1")
    });
    let note = cx.read(|cx| {
        crate::inbox::Messages::get(cx)
            .inbox("asker-int")
            .iter()
            .find(|m| m.id == "council:run1")
            .unwrap()
            .text
            .clone()
    });
    assert!(
        note.contains("Interrupted") && note.contains("whole result"),
        "{note}"
    );
}

#[gpui::test]
fn an_interrupted_agent_council_closes_and_notifies_on_startup(cx: &mut TestAppContext) {
    use std::sync::Arc;

    use detached_core::council::record::{Event, Record, Subject};
    use detached_core::inbox::{ActiveCouncil, Inbox, Message, Saved, Store};
    let cli = detached_core::testutil::claude::fake();
    let mut boot_dir = std::path::PathBuf::new();
    let mut ended_dir = std::path::PathBuf::new();
    let f = boot_on(cx, &cli, &[], &CLAUDE, |core| {
        let repo = core.data_dir.parent().unwrap().join("repo");
        let head = out(&core.env(), &repo, &["rev-parse", "HEAD"], Kind::Read)
            .unwrap()
            .trim()
            .to_string();
        let common = out(
            &core.env(),
            &repo,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            Kind::Read,
        )
        .unwrap();
        let base_dir = Path::new(common.trim()).join("detached/council/main");
        let started = || record::Started {
            subject: Subject {
                repo: repo.display().to_string(),
                branch: "main".into(),
                remote: false,
                base: "main".into(),
                base_sha: head.clone(),
                head_sha: head.clone(),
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
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        };
        // 1. Interrupted mid-run (RunStarted without RunEnded).
        let r1 = Record::create(&base_dir.join("run-boot")).unwrap();
        boot_dir = r1.dir.clone();
        r1.append(
            1,
            &Event::Asker {
                session: "boot-asker".into(),
            },
        )
        .unwrap();
        r1.append(2, &Event::RunStarted(Box::new(started())))
            .unwrap();
        // 2. Ended before crash, delivered to one asker and missing for the other.
        let r2 = Record::create(&base_dir.join("run-ended")).unwrap();
        ended_dir = r2.dir.clone();
        r2.append(
            1,
            &Event::Asker {
                session: "ended-kept".into(),
            },
        )
        .unwrap();
        r2.append(
            2,
            &Event::Asker {
                session: "ended-new".into(),
            },
        )
        .unwrap();
        r2.append(3, &Event::RunStarted(Box::new(started())))
            .unwrap();
        r2.append(4, &Event::RunEnded(End::Done { gate: None }))
            .unwrap();
        // 3. Crashed during Phase::Preparing (no RunStarted / no record dir).
        let mut saved = Saved::default();
        for id in ["boot-asker", "ended-kept", "ended-new", "prep-asker"] {
            saved.wake.insert(id.into());
        }
        saved.inboxes.insert(
            "ended-kept".into(),
            Arc::new(Inbox {
                messages: vec![Message {
                    id: "council:run-ended".into(),
                    from: "detached".into(),
                    text: "already kept".into(),
                    reply_to: None,
                    read: true,
                    read_bytes: 0,
                    report: true,
                    worker: None,
                    at: None,
                }],
            }),
        );
        saved.councils.insert(
            "run-boot".into(),
            ActiveCouncil {
                workspace: String::new(),
                repo: repo.display().to_string(),
                task: "main".into(),
                title: "Review `main`".into(),
                askers: vec!["boot-asker".into()],
            },
        );
        saved.councils.insert(
            "run-ended".into(),
            ActiveCouncil {
                workspace: String::new(),
                repo: repo.display().to_string(),
                task: "main".into(),
                title: "Review `main`".into(),
                askers: vec!["ended-new".into()],
            },
        );
        saved.councils.insert(
            "run-prep".into(),
            ActiveCouncil {
                workspace: String::new(),
                repo: repo.display().to_string(),
                task: "main".into(),
                title: "Review `main`".into(),
                askers: vec!["prep-asker".into()],
            },
        );
        Store::open(core).unwrap().save(&saved).unwrap();
    });
    wait_for(cx, LONG, |cx| {
        let m = crate::inbox::Messages::get(cx);
        m.saved.councils.is_empty()
            && m.inbox("boot-asker")
                .iter()
                .any(|msg| msg.id == "council:run-boot")
            && m.inbox("ended-new")
                .iter()
                .any(|msg| msg.id == "council:run-ended")
            && m.inbox("prep-asker")
                .iter()
                .any(|msg| msg.id == "council:run-prep")
    });
    assert_eq!(
        State::replay(&record::read(&boot_dir).unwrap()).ended,
        Some(End::Interrupted)
    );
    assert_eq!(
        State::replay(&record::read(&ended_dir).unwrap()).ended,
        Some(End::Done { gate: None })
    );
    let text = |who: &str, id: &str| {
        cx.read(|cx| {
            crate::inbox::Messages::get(cx)
                .inbox(who)
                .iter()
                .find(|msg| msg.id == id)
                .unwrap()
                .text
                .clone()
        })
    };
    let boot = text("boot-asker", "council:run-boot");
    assert!(
        boot.contains("Interrupted") && boot.contains("whole result"),
        "{boot}"
    );
    let ended = text("ended-new", "council:run-ended");
    assert!(
        ended.contains(": Done.") && ended.contains("whole result"),
        "{ended}"
    );
    assert_eq!(text("ended-kept", "council:run-ended"), "already kept");
    let prep = text("prep-asker", "council:run-prep");
    assert!(
        prep.contains("Review `main`")
            && prep.contains("Interrupted")
            && prep.contains("whole result"),
        "{prep}"
    );
    drop(f);
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.flat_map(|e| match e.path().is_dir() {
        true => walk(&e.path()),
        false => vec![e.path()],
    })
    .collect()
}

#[test]
fn activity_cuts_a_sentence_that_ends_in_a_multibyte_char() {
    assert_eq!(live::last_sentence("Checking…"), "Checking…");
    assert_eq!(
        live::last_sentence("Done. Now checking the cache…"),
        "Now checking the cache…"
    );
    assert_eq!(live::last_sentence("é"), "é");
}

#[gpui::test]
fn the_state_check_holds_the_run_until_it_is_in(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    std::fs::write(
        f.dir.path().join("claude-config/fake.json"),
        json!({"sandbox": "off"}).to_string(),
    )
    .unwrap();
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let write = format!(
        "fake: write junk.txt x;{};{}",
        verdict("f1-1", "confirmed"),
        done()
    );
    role(&f, "verifier", &write);
    let p = start(&f, "gate", cx);
    cx.executor().allow_parking();
    let deadline = std::time::Instant::now() + detached_core::testutil::scaled(LONG);
    // A tick may come at any time, the check's included.
    while !matches!(
        p.read_with(cx, |p, _| p.phase.clone()),
        Phase::Ended | Phase::Failed(_)
    ) {
        assert!(
            std::time::Instant::now() < deadline,
            "council did not finish: {:?}",
            p.read_with(cx, |p, _| p.phase.clone())
        );
        p.update(cx, |p, cx| p.schedule(cx));
        let t = cx.executor().timer(Duration::from_millis(5));
        cx.foreground_executor().block_test(t);
    }
    let s = p.read_with(cx, |p, _| p.state.clone());
    let reason = "verify failed: a verifier changed the pinned tree again".to_string();
    assert_eq!(s.ended, Some(End::Failed { reason }));
}

#[cfg(unix)]
#[gpui::test]
fn a_cancel_while_it_waits_for_the_untrusted_root_ends_it_unstarted(cx: &mut TestAppContext) {
    use detached_core::council::root;
    let f = boot(cx);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let held = root::lock(&root::root(&f.core), &|| false).unwrap();
    let p = start(&f, "review", cx);
    for _ in 0..50 {
        let t = cx.executor().timer(Duration::from_millis(20));
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(t);
    }
    assert_eq!(p.read_with(cx, |p, _| p.phase.clone()), Phase::Preparing);
    p.update(cx, |p, cx| p.cancel(cx));
    wait_for(cx, LONG, |cx| p.read(cx).phase != Phase::Preparing);
    assert_eq!(
        p.read_with(cx, |p, _| p.phase.clone()),
        Phase::Failed("Cancelled before it started".into())
    );
    assert!(p.read_with(cx, |p, _| p.live.is_empty()));
    drop(held);
}

#[cfg(windows)]
#[gpui::test]
fn an_untrusted_council_refuses_until_wsl_runs_it(cx: &mut TestAppContext) {
    let f = boot(cx);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).phase != Phase::Preparing);
    let phase = p.read_with(cx, |p, _| p.phase.clone());
    assert!(
        matches!(&phase, Phase::Failed(e) if e.contains("needs WSL")),
        "{phase:?}"
    );
    assert!(p.read_with(cx, |p, _| p.live.is_empty()));
}

#[gpui::test]
fn a_spent_budget_pauses_before_the_next_participant_starts(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start_with(&f, "review", Some(50), cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.paused.is_some());
    p.read_with(cx, |p, _| {
        assert!(
            p.state
                .paused
                .as_deref()
                .unwrap()
                .starts_with("The budget of 50 tokens")
        );
        assert!(
            p.live.iter().all(|l| l.stage == Stage::Find),
            "no verifier started"
        );
    });
    p.update(cx, |p, cx| p.resume(cx));
    assert!(record::verified(&ended(&p, cx).findings[0]));
}

#[gpui::test]
fn a_verifier_done_without_a_verdict_fails_and_the_gate_is_incomplete(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    let done = done();
    role(
        &f,
        "verifier",
        &format!("fake: {done}\nfake-resume: {done}"),
    );
    let p = start(&f, "gate", cx);
    let s = ended(&p, cx);
    let v = s
        .participants
        .iter()
        .find(|p| p.stage == Stage::Verify)
        .unwrap();
    assert_eq!((v.status, v.attempt), (Status::Degraded, 3));
    assert!(v.cause.contains("without a verdict"), "{}", v.cause);
    assert_eq!(
        s.ended,
        Some(End::Done {
            gate: Some(Gate::Incomplete)
        })
    );
}

#[gpui::test]
fn a_three_round_loop_ends_with_its_majors_fixed_or_dismissed_with_reasons(
    cx: &mut TestAppContext,
) {
    use detached_core::council::record::Disposition;
    use detached_core::council::track::{self, Fate, Mark};
    let f = boot(cx);
    trust(&f);
    let lines: String = (1..=20).map(|i| format!("line {i}\n")).collect();
    let commit = |file: &str, text: &str| {
        git(&f, &["switch", "-q", "feat"]);
        std::fs::write(Path::new(&f.repo).join(file), text).unwrap();
        git(&f, &["add", "-A"]);
        git(&f, &["commit", "-qm", "edit"]);
        git(&f, &["switch", "-q", "main"]);
    };
    commit("b.txt", &lines);
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    let b = |title: &str| {
        let args = json!({"severity": "major", "class": "correctness", "title": title,
            "body": "b", "file": "b.txt", "line": 5, "quote": "line 5", "lenses": ["bugs"]});
        format!("act {}", json!({"action": "report_finding", "args": args}))
    };
    let same = |id: &str| {
        let args = json!({"finding": id, "verdict": "confirmed", "quote": "line 5",
            "same_as": "e1"});
        format!("act {}", json!({"action": "report_verdict", "args": args}))
    };
    let verify = format!(
        "fake: {};{};{};{}",
        verdict("f1-1", "confirmed"),
        same("f1-1"),
        same("f1-2"),
        done()
    );
    role(&f, "verifier", &verify);
    let track = || {
        let rounds = track::rounds(&f.core, Path::new(&f.repo), "feat").unwrap();
        let refs: Vec<(&str, &State)> = rounds.iter().map(|(r, s)| (r.as_str(), s)).collect();
        track::track(&refs, &Default::default())
    };

    role(
        &f,
        "f1",
        &format!(
            "fake: {};{};{}",
            finding(1, LINE),
            b("Index past the end"),
            done()
        ),
    );
    ended(&start(&f, "gate", cx), cx);
    assert_eq!(track().gating().count(), 2);

    // The owner fixes the first by hand.
    commit("a.txt", "let x = 2\n");
    role(
        &f,
        "f1",
        &format!("fake: {};{}", b("Reads one past the end"), done()),
    );
    let p = start(&f, "gate", cx);
    ended(&p, cx);
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let brief = std::fs::read_to_string(record_dir(&f, &task, &run).join("brief/verify-f1-1.md"));
    assert!(
        brief.unwrap().contains(r#""earlier": ["#),
        "the verifier sees the earlier one"
    );
    let k = track();
    assert_eq!(k.threads[0].fate, Fate::Fixed);
    assert_eq!(k.threads[1].marks[1], Some(Mark::StillOpen("f1-1".into())));
    assert!(!k.stops(), "the second is still open");

    let why = "the caller checks the bound".to_string();
    let t = cx.update(|cx| {
        live::dispose(
            [&f.repo, &task, &run, "f1-1"],
            Disposition::Dismissed,
            Some(why.clone()),
            cx,
        )
    });
    cx.executor().allow_parking();
    cx.foreground_executor().block_test(t).unwrap();
    assert_eq!(p.read_with(cx, |p, _| p.state.dispositions.len()), 1);

    role(
        &f,
        "f1",
        &format!("fake: {};{}", b("Off by one in the index"), done()),
    );
    ended(&start(&f, "gate", cx), cx);
    let k = track();
    assert_eq!(k.threads.len(), 2);
    assert_eq!(
        k.threads[0].marks,
        [Some(Mark::New("f1-1".into())), Some(Mark::Fixed), None]
    );
    assert_eq!(k.threads[1].fate, Fate::Dismissed(why));
    assert_eq!(
        k.threads[1].marks[2],
        Some(Mark::DismissedBefore("f1-1".into()))
    );
    assert!(k.stops());
}

#[test]
fn the_next_round_keeps_the_owner_s_trust_choice_budget_and_codex() {
    use detached_core::council::record::{Event, Started, Subject};
    let started = |untrusted: bool, budget| {
        let subject = Subject {
            repo: "/r".into(),
            branch: "feat".into(),
            remote: false,
            base: "main".into(),
            base_sha: "a".into(),
            head_sha: "b".into(),
            of: Default::default(),
        };
        let e = Event::RunStarted(Box::new(Started {
            subject,
            mode: "review".into(),
            trusted: !untrusted,
            seats: vec![],
            prompts: Default::default(),
            cli: None,
            schema: record::SCHEMA,
            limits: vec![],
            priors: vec![],
            untrusted,
            budget,
            codex: untrusted,
            ask: None,
            depth: Default::default(),
            lenses: vec![],
            session: None,
            who: Default::default(),
        }));
        State::replay(&[(1, e)])
    };
    let rounds = |s: State| super::Rounds {
        runs: vec![],
        errors: vec![],
        tasks: Default::default(),
        records: [(("feat".to_string(), "r1".to_string()), s)].into(),
    };
    let next = rounds(started(true, Some(9))).next("feat").unwrap();
    assert_eq!(
        (next.mode.as_str(), next.untrusted, next.budget, next.codex),
        ("gate", true, Some(9), true)
    );
    let next = rounds(started(false, None)).next("feat").unwrap();
    assert!(!next.untrusted && !next.codex);
    let over = |of: record::Of| {
        let mut s = started(false, None);
        s.started.as_mut().unwrap().subject.of = of;
        rounds(s).next("feat").map(|n| n.over)
    };
    let issue = record::Of::Issue {
        number: 3,
        title: String::new(),
        author: String::new(),
        url: String::new(),
    };
    assert_eq!(over(issue), None, "an issue has no diff to gate");
    let doc = record::Of::Document {
        path: "PLAN.md".into(),
    };
    assert_eq!(over(doc), None);
    let mr = record::Of::Mr {
        number: 7,
        title: String::new(),
        author: String::new(),
        url: String::new(),
        remote: "origin".into(),
        head_ref: String::new(),
        fork: false,
    };
    assert_eq!(over(mr), Some(detached_core::council::run::Over::Mr(7)));
}

#[gpui::test]
fn a_host_council_ticks_without_clients_and_replays_its_record_on_reconnect(
    cx: &mut TestAppContext,
) {
    use crate::calls::CouncilAction;
    use crate::remote::{LinkState, Remote};
    use crate::workspace::Workspace;

    let _client = crate::boot(cx);
    let mut host = cx.new_app();
    let f = boot(&mut host);
    f.list(&mut host);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: say stuck;first stuck hang\nfake-resume: {}", done()),
    );
    let home = host.read(|cx| Workspace::get(cx).local_id().clone());
    let connect = |host: &TestAppContext, cx: &mut TestAppContext| {
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("home".into(), home.workspace.clone(), server, cx))
        });
        wait_for(cx, LONG, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        (remote, scope)
    };
    let (remote, scope) = connect(&host, cx);
    let executor = cx.foreground_executor().clone();
    let start = Start {
        repo: f.repo.clone(),
        branch: "feat".into(),
        base: "main".into(),
        mode: "review".into(),
        ..Default::default()
    };
    let preview = executor
        .block_test(cx.read(|cx| scope.preview_council(cx, start.clone())))
        .unwrap();
    let start = Start {
        head: Some(preview.subject.head_sha),
        ..start
    };
    let id = executor
        .block_test(cx.read(|cx| scope.start_council(cx, start.clone())))
        .unwrap();
    let owner = host.read(|cx| live::find_in(&home, cx, &id.repo, &id.task, &id.run).unwrap());
    let mirror = |cx: &gpui::App| live::find_in(scope.id(), cx, &id.repo, &id.task, &id.run);
    let (phase, running) = crate::wait_on(
        cx,
        LONG,
        |cx| {
            mirror(cx).map(|p| {
                let p = p.read(cx);
                let running = p
                    .live
                    .iter()
                    .any(|l| l.status == live::Status::Running && l.session.is_none());
                (p.phase.clone(), running)
            })
        },
        |state| {
            state.as_ref().is_some_and(|(phase, running)| {
                *running || matches!(phase, Phase::Failed(_) | Phase::Ended)
            })
        },
    )
    .unwrap();
    assert!(
        running,
        "the host Council reached {phase:?} before running a participant"
    );
    let first = cx.read(|cx| mirror(cx).unwrap());
    wait_for(&mut host, LONG, |cx| {
        owner
            .read(cx)
            .live
            .first()
            .and_then(|l| l.session.as_ref())
            .is_some_and(|s| {
                s.read(cx).state == crate::session::State::Running
                    && s.read(cx)
                        .items
                        .iter()
                        .any(|i| matches!(i, crate::session::Item::Text(_)))
            })
    });
    let entry = host.read(|cx| owner.read(cx).live[0].activity(cx).unwrap().0.to_owned());
    wait_for(cx, LONG, |cx| {
        first
            .read(cx)
            .live
            .first()
            .is_some_and(|live| live.activity(cx).is_some_and(|(id, _)| id == entry))
    });
    let load = host.read(|cx| {
        let council = owner.read(cx);
        let mission = super::owner::council_mission(council.scope(), council, cx).0;
        crate::workset::load::read(cx, council.scope(), &mission)
    });
    let Reply::Workset(WorksetReply::Load(load)) = load().unwrap() else {
        panic!("the load of the mission");
    };
    assert!(load.of.contains_key(&entry));
    drop(remote);
    wait_for(&mut host, LONG, |cx| {
        crate::remote::subscribed(cx).is_empty()
    });
    let before = cx.read(|cx| first.read(cx).events().len());
    host.executor().advance_clock(Duration::from_secs(200));
    let final_state = ended(&owner, &mut host);
    assert_eq!(final_state.participants[0].attempt, 2);
    assert_eq!(cx.read(|cx| first.read(cx).events().len()), before);

    let (_remote, scope) = connect(&host, cx);
    let disk = record_dir(&f, &id.task, &id.run);
    let expected = host.read(|cx| owner.read(cx).events().to_vec());
    wait_for(&mut host, LONG, |_| {
        record::read(&disk).is_ok_and(|events| events == expected)
    });
    cx.read(|cx| {
        let again = mirror(cx).unwrap();
        assert_eq!(again.entity_id(), first.entity_id());
        let run = again.read(cx);
        assert_eq!(run.phase, Phase::Ended);
        assert_eq!(run.events(), expected);
        assert_eq!(run.tokens(cx), final_state.tokens());
        assert!(live::all(cx).is_empty());
    });
    let history = executor
        .block_test(cx.read(|cx| scope.council_history(cx, id.repo.clone(), false)))
        .unwrap();
    let state = &history.records[&(id.task, id.run)];
    assert_eq!(
        serde_json::to_value(state).unwrap(),
        serde_json::to_value(State::replay(&expected)).unwrap(),
    );

    role(&f, "f1", "fake: say waiting;hang");
    let second = executor
        .block_test(cx.read(|cx| scope.start_council(cx, start)))
        .unwrap();
    let stopped =
        |cx: &gpui::App| live::find_in(scope.id(), cx, &second.repo, &second.task, &second.run);
    wait_for(cx, LONG, |cx| {
        stopped(cx).is_some_and(|p| p.read(cx).phase == Phase::Running)
    });
    executor
        .block_test(cx.read(|cx| scope.council_action(cx, second.clone(), CouncilAction::Stop)))
        .unwrap();
    wait_for(cx, LONG, |cx| {
        stopped(cx).is_some_and(|p| {
            let p = p.read(cx);
            p.phase == Phase::Ended && p.state.ended == Some(End::Cancelled)
        })
    });
}

#[gpui::test]
fn starting_a_main_checkout_council_while_a_named_session_is_active_stamps_main(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    f.list(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {}", done()));
    let ws = cx.update(|cx| {
        crate::workspace::Workspace::get(cx)
            .id()
            .unwrap()
            .to_string()
    });
    let wt = f.dir.path().join("topic");
    git(
        &f,
        &["worktree", "add", "-b", "topic", wt.to_str().unwrap()],
    );
    let set = detached_core::sessions::adopt(&f.core, &ws, "Topic", &[wt.to_str().unwrap().into()])
        .unwrap();
    let member = set.members[0].path.clone();
    trust_repos(&f, &[f.repo.as_str(), member.as_str()]);
    cx.update(|cx| {
        crate::workspace::Workspace::global(cx)
            .update(cx, |w, cx| w.session_saved(&ws, set.clone(), true, cx));
    });
    assert_eq!(
        cx.read(|cx| crate::workspace::Workspace::get(cx).session_id().to_owned()),
        set.id
    );

    let main_run = start(&f, "review", cx);
    let main_state = ended(&main_run, cx);
    assert_eq!(
        main_state.started.as_ref().unwrap().session.as_deref(),
        Some(detached_core::sessions::MAIN),
        "main checkout council must be scoped to MAIN, not the active named session"
    );

    let member_run = cx.update(|cx| {
        live::start(
            Start {
                repo: member.clone(),
                branch: "topic".into(),
                base: "main".into(),
                mode: "review".into(),
                ..Default::default()
            },
            cx,
        )
    });
    let member_state = ended(&member_run, cx);
    assert_eq!(
        member_state.started.as_ref().unwrap().session.as_deref(),
        Some(set.id.as_str())
    );
}

#[gpui::test]
fn concurrent_429s_take_one_backoff_step_and_completion_resets_it(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1", "f2", "f3", "f4"]);
    role(
        &f,
        "f1",
        &format!(
            "fake: wait go;first lim-f1 fail 429 rate limit exceeded;{};{}\nfake-resume: {};{}",
            finding(1, LINE),
            done(),
            finding(1, LINE),
            done()
        ),
    );
    for n in ["f2", "f3", "f4"] {
        role(
            &f,
            n,
            &format!(
                "fake: wait go;first lim-{n} fail 429 rate limit exceeded;{}\nfake-resume: {}",
                done(),
                done()
            ),
        );
    }
    role(
        &f,
        "verifier",
        &format!(
            "fake: first lim-v fail 429 rate limit exceeded;{};{}\nfake-resume: {};{}",
            verdict("f1-1", "confirmed"),
            done(),
            verdict("f1-1", "confirmed"),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    // Every finder is prompted before any fails, so the four 429s land in one back-off window.
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.live.len() == 4
            && p.live.iter().all(|l| {
                l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
            })
    });
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    // An idle session's 429 may still be on its way to the council, which then asks for a new prompt.
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.state.paused.is_some() && p.live.len() == 4 && p.live.iter().all(|l| !l.prompted)
    });
    p.read_with(cx, |p, _| {
        assert_eq!(
            p.state.paused.as_deref(),
            Some("Rate limited: backing off 5 min")
        );
        assert!(!p.paused_for_owner());
    });
    clock::pass(cx, Duration::from_secs(5 * 60 + 10));
    // Finders finish and reset backoffs, so the verifier's 429 starts at 5 minutes again.
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.state.stage == Some(Stage::Verify) && p.state.paused.is_some()
    });
    p.read_with(cx, |p, _| {
        assert_eq!(
            p.state.paused.as_deref(),
            Some("Rate limited: backing off 5 min")
        );
    });
    clock::pass(cx, Duration::from_secs(5 * 60 + 10));
    let s = ended(&p, cx);
    assert_eq!(s.participants.len(), 5);
    assert!(
        s.participants
            .iter()
            .all(|p| p.status == Status::Done && p.attempt == 1)
    );
}

#[gpui::test]
fn a_back_off_does_not_last_longer_when_the_machine_sleeps(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(
        &f,
        "f1",
        &format!(
            "fake: first lim fail 429 rate limit exceeded;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| p.read(cx).state.paused.is_some());
    cx.update(|cx| clock::sleep(cx, Duration::from_secs(6 * 60)));
    cx.executor().advance_clock(Duration::from_secs(60));
    cx.run_until_parked();
    p.read_with(cx, |p, _| assert_eq!(p.state.paused, None));
    let s = ended(&p, cx);
    assert_eq!(
        (s.participants[0].status, s.participants[0].attempt),
        (Status::Done, 1)
    );
}

#[gpui::test]
fn a_verifier_stuck_in_starting_times_out_after_stall(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    role(
        &f,
        "f1",
        &format!("fake: wait go;{};{}", finding(1, LINE), done()),
    );
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        p.read(cx)
            .live
            .first()
            .and_then(|l| l.session.as_ref())
            .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
    });
    let cfg = f.dir.path().join("claude-config");
    std::fs::write(
        cfg.join("fake.json"),
        json!({"init_wait": "init_go"}).to_string(),
    )
    .unwrap();
    std::fs::write(cfg.join("go"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.iter().any(|l| {
            l.stage == Stage::Verify
                && l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Starting)
        })
    });
    let stall = cx.read(|cx| live::limits(cx).stall);
    cx.executor().advance_clock(Duration::from_secs(stall + 10));
    wait_for(cx, LONG, |cx| {
        let s = &p.read(cx).state;
        s.participants
            .iter()
            .any(|x| x.stage == Stage::Verify && x.attempt == 2)
            && s.timeline
                .iter()
                .any(|e| e.kind == "attempt" && e.text.starts_with("Stalled:"))
    });
    std::fs::write(cfg.join("init_go"), "").unwrap();
    let s = ended(&p, cx);
    let v = s
        .participants
        .iter()
        .find(|x| x.stage == Stage::Verify)
        .unwrap();
    assert_eq!((v.status, v.attempt), (Status::Done, 2), "{:?}", s.timeline);
}

#[gpui::test]
fn offline_recovery_refreshes_and_prompts_idle_sibling_without_stalling(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    let mut cfg = marks::load(&f.core);
    cfg.cap = Some(2);
    f.core.set_block(marks::BLOCK, cfg).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(2));
    mode(&f, "review", &["find"], &["f1", "f2", "f3"]);
    role(&f, "f1", &format!("fake: wait go1;{}", done()));
    role(
        &f,
        "f2",
        &format!("fake: wait go2;first died die\nfake-resume: {}", done()),
    );
    role(&f, "f3", &format!("fake: {}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        ["f1", "f2"].iter().all(|name| {
            p.live
                .iter()
                .find(|l| l.name == *name)
                .and_then(|l| l.session.as_ref())
                .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
        })
    });
    let claude_cfg = f.dir.path().join("claude-config");
    std::fs::write(
        claude_cfg.join("fake.json"),
        json!({"init_wait": "init_go"}).to_string(),
    )
    .unwrap();
    std::fs::write(claude_cfg.join("go1"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.iter().any(|l| {
            l.name == "f3"
                && l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Starting)
        })
    });
    cx.update(|cx| live::set_reach(cx, || false));
    std::fs::write(claude_cfg.join("go2"), "").unwrap();
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_some());
    // Outage lasts past the stall limit; f3 reaches Idle while paused and must be prompted on recovery.
    let stall = cx.read(|cx| live::limits(cx).stall);
    cx.executor().advance_clock(Duration::from_secs(stall + 60));
    std::fs::write(claude_cfg.join("init_go"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.iter().any(|l| {
            l.name == "f3"
                && l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Idle)
        })
    });
    cx.update(|cx| live::set_reach(cx, || true));
    cx.executor().advance_clock(Duration::from_secs(35));
    let s = ended(&p, cx);
    assert!(
        s.participants
            .iter()
            .all(|x| x.status == Status::Done && x.attempt == 1),
        "{:?}",
        s.timeline
    );
}

#[gpui::test]
fn ticking_runs_only_while_a_council_is_live(cx: &mut TestAppContext) {
    use gpui::AppContext;

    struct Probe {
        _tick: gpui::Task<()>,
    }

    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: wait go;{}", done()));

    let ticks = Rc::new(Cell::new(0usize));
    let count = ticks.clone();
    let (_probe, _obs) = cx.update(|cx| {
        let probe = cx.new(|cx| Probe {
            _tick: live::ticking(cx),
        });
        let obs = cx.observe(&probe, move |_, _| count.set(count.get() + 1));
        (probe, obs)
    });

    let advance = |cx: &mut TestAppContext, d| {
        cx.executor().advance_clock(d);
        cx.run_until_parked();
    };
    cx.run_until_parked();
    advance(cx, Duration::from_secs(10));
    advance(cx, Duration::from_millis(500));
    assert_eq!(ticks.get(), 0, "no ticks while idle");

    let p = start(&f, "review", cx);
    cx.run_until_parked();
    advance(cx, Duration::from_millis(500));
    assert_eq!(ticks.get(), 0, "timer starts when the run starts");
    advance(cx, Duration::from_millis(500));
    assert_eq!(ticks.get(), 1, "expected tick 1 s after run started");

    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    ended(&p, cx);
    advance(cx, Duration::from_secs(1));
    let after_end = ticks.get();
    advance(cx, Duration::from_secs(10));
    advance(cx, Duration::from_millis(500));
    assert_eq!(ticks.get(), after_end, "ticking must stop once idle");

    std::fs::remove_file(f.dir.path().join("claude-config/go")).unwrap();
    let second = start(&f, "review", cx);
    cx.run_until_parked();
    advance(cx, Duration::from_millis(500));
    assert_eq!(ticks.get(), after_end, "no pre-armed idle timer");
    advance(cx, Duration::from_millis(500));
    assert_eq!(
        ticks.get(),
        after_end + 1,
        "ticking resumes 1 s after start"
    );
    second.update(cx, |p, cx| p.cancel(cx));
    wait_for(cx, LONG, |cx| {
        matches!(second.read(cx).phase, Phase::Ended | Phase::Failed(_))
    });
}

#[gpui::test]
fn ended_runs_past_the_cap_leave_councils_and_stay_queryable_from_disk(cx: &mut TestAppContext) {
    use crate::host::Identity;

    let f = boot(cx);
    trust(&f);
    f.list(cx);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));

    let p = start(&f, "review", cx);
    p.update(cx, |p, cx| p.add_asker("s1".into(), cx));
    let hold = cx.update(|cx| live::hold(&p, cx));
    let run = p.read_with(cx, |p, _| p.run.clone());
    ended(&p, cx);
    assert_eq!(cx.read(|cx| live::all(cx).len()), 1);

    drop(hold);
    // The release runs when this update flushes its effects.
    cx.update(|_| {});
    assert_eq!(cx.read(|cx| live::all(cx).len()), 1);
    cx.update(|cx| live::prune_to(0, cx));
    assert!(cx.read(|cx| live::all(cx).is_empty()));

    let query = |who: Identity, q: &str, cx: &mut TestAppContext| {
        let t = cx.update(|cx| crate::host::query(cx, &who, q));
        cx.executor().allow_parking();
        cx.foreground_executor().block_test(t).unwrap()
    };
    let q = format!("{{ councils(run: {run:?}) {{ run findings {{ id }} }} }}");
    let owner = query(Identity::owner(), &q, cx);
    assert_eq!(owner["data"]["councils"][0]["run"], run);
    assert_eq!(owner["data"]["councils"][0]["findings"][0]["id"], "f1-1");
    let asker = Identity {
        session: Some("s1".into()),
        ..Identity::of(detached_core::backend::Kind::Chat, &f.repo)
    };
    let got = query(asker, &q, cx);
    assert_eq!(got["data"]["councils"][0]["run"], run);
    let other = Identity {
        session: Some("s2".into()),
        ..Identity::of(detached_core::backend::Kind::Chat, &f.repo)
    };
    assert_eq!(query(other, &q, cx)["data"]["councils"], json!([]));
}

#[gpui::test]
fn closing_an_interrupted_run_records_an_unreadable_finder_tree_as_kept(cx: &mut TestAppContext) {
    use detached_core::council::record::{Event, Record, SCHEMA, Started, Subject};
    use detached_core::council::{run, tree};

    let f = boot(cx);
    trust(&f);
    f.list(cx);
    let sha = git(&f, &["rev-parse", "feat"]).trim().to_owned();
    let base_sha = git(&f, &["rev-parse", "main"]).trim().to_owned();
    let dir = run::dir(&f.core, Path::new(&f.repo), "feat", "r1").unwrap();
    let rec = Record::create(&dir).unwrap();
    let started = Started {
        subject: Subject {
            repo: f.repo.clone(),
            branch: "feat".into(),
            remote: false,
            base: "main".into(),
            base_sha,
            head_sha: sha,
            of: Default::default(),
        },
        mode: "review".into(),
        trusted: true,
        seats: vec![],
        prompts: Default::default(),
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
        session: None,
        who: Default::default(),
    };
    rec.append(record::now(), &Event::RunStarted(Box::new(started)))
        .unwrap();
    let finder = tree::trusted_root(&f.core, "r1").join("finders").join("f1");
    std::fs::create_dir_all(&finder).unwrap();
    std::fs::write(finder.join(".git"), "broken").unwrap();

    let scope = cx.read(|cx| crate::workspace::Workspace::get(cx).local_id().clone());
    let closed = cx.update(|cx| live::close_in(scope, &f.repo, "feat", "r1", cx));
    cx.foreground_executor().block_test(closed).unwrap();

    let state = State::replay(&record::read(&dir).unwrap());
    assert_eq!(state.ended, Some(End::Interrupted));
    assert_eq!(state.kept.len(), 1);
    assert_eq!(state.kept[0].0, "f1");
    assert_eq!(state.kept[0].1, "detached-run/r1/f1");
    assert!(state.kept[0].2);
    assert!(finder.is_dir());
}

#[gpui::test]
fn a_gate_ignores_a_dismissed_finding_unless_its_severity_rose(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1"]);
    mode(&f, "gate", &["find", "verify", "gate"], &["f1"]);
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let r1 = start(&f, "review", cx);
    let _ = ended(&r1, cx);
    let (task, run1) = r1.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let rec = record::Record {
        dir: record_dir(&f, &task, &run1),
    };
    rec.append(
        record::now(),
        &record::Event::Disposition {
            finding: "f1-1".into(),
            disposition: record::Disposition::Dismissed,
            reason: Some("intended".into()),
        },
    )
    .unwrap();

    let same = format!(
        "act {}",
        json!({"action": "report_verdict", "args": {"finding": "f1-1", "verdict": "confirmed", "quote": LINE, "same_as": "e1"}})
    );
    role(&f, "verifier", &format!("fake: {};{}", same, done()));
    let r2 = start(&f, "gate", cx);
    let s2 = ended(&r2, cx);
    assert_eq!(
        s2.ended,
        Some(End::Done {
            gate: Some(Gate::Ship)
        })
    );
    let text = live::summary("r2", "Gate `feat`", &s2, None, true);
    assert!(
        text.contains("dismissed before"),
        "summary should mark the dismissed finding: {text}"
    );

    let critical = finding(1, LINE).replace("\"major\"", "\"critical\"");
    role(&f, "f1", &format!("fake: {};{}", critical, done()));
    let r3 = start(&f, "gate", cx);
    let s3 = ended(&r3, cx);
    assert_eq!(
        s3.ended,
        Some(End::Done {
            gate: Some(Gate::Block)
        })
    );
}

#[gpui::test]
fn a_short_outage_does_not_lift_a_budget_pause_and_lifts_an_expired_limit_wait(
    cx: &mut TestAppContext,
) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find", "verify"], &["f1", "f2"]);
    role(
        &f,
        "f1",
        &format!("fake: wait go1;{};{}", finding(1, LINE), done()),
    );
    role(
        &f,
        "f2",
        &format!("fake: wait go2;first died die\nfake-resume: {}", done()),
    );
    role(
        &f,
        "verifier",
        &format!("fake: {};{}", verdict("f1-1", "confirmed"), done()),
    );
    let p = start_with(&f, "review", Some(50), cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.live.len() == 2
            && p.live.iter().all(|l| {
                l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
            })
    });
    let cfg = f.dir.path().join("claude-config");
    std::fs::write(cfg.join("go1"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx)
            .state
            .paused
            .as_deref()
            .is_some_and(|r| r.starts_with("The budget of 50 tokens"))
    });
    cx.update(|cx| live::set_reach(cx, || false));
    std::fs::write(cfg.join("go2"), "").unwrap();
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_some());
    p.read_with(cx, |p, _| {
        assert!(
            p.state
                .paused
                .as_deref()
                .is_some_and(|r| r.starts_with("The budget of 50 tokens")),
            "offline overwrote budget pause: {:?}",
            p.state.paused
        );
    });
    cx.update(|cx| live::set_reach(cx, || true));
    cx.executor().advance_clock(Duration::from_secs(35));
    wait_for(cx, LONG, |cx| p.read(cx).offline.is_none());
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    p.read_with(cx, |p, _| {
        assert!(
            p.state
                .paused
                .as_deref()
                .is_some_and(|r| r.starts_with("The budget of 50 tokens")),
            "budget pause lifted after outage: {:?}",
            p.state.paused
        );
        assert!(p.paused_for_owner());
        assert!(p.live.iter().all(|l| l.stage == Stage::Find));
    });
    p.update(cx, |p, cx| p.resume(cx));
    assert!(record::verified(&ended(&p, cx).findings[0]));

    mode(&f, "limited", &["find"], &["l1", "l2"]);
    role(
        &f,
        "l1",
        &format!(
            "fake: wait go3;first lim fail 429 rate limit exceeded;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    role(
        &f,
        "l2",
        &format!("fake: wait go4;first die2 die\nfake-resume: {}", done()),
    );
    let p2 = start(&f, "limited", cx);
    wait_for(cx, LONG, |cx| {
        let p = p2.read(cx);
        p.live.len() == 2
            && p.live.iter().all(|l| {
                l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
            })
    });
    std::fs::write(cfg.join("go3"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p2.read(cx).state.paused.as_deref() == Some("Rate limited: backing off 5 min")
    });
    cx.update(|cx| live::set_reach(cx, || false));
    std::fs::write(cfg.join("go4"), "").unwrap();
    wait_for(cx, LONG, |cx| p2.read(cx).offline.is_some());
    clock::pass(cx, Duration::from_secs(6 * 60));
    cx.run_until_parked();
    assert!(p2.read_with(cx, |p, _| p.state.paused.is_some()));
    cx.update(|cx| live::set_reach(cx, || true));
    cx.executor().advance_clock(Duration::from_secs(35));
    let s = ended(&p2, cx);
    assert!(s.participants.iter().all(|x| x.status == Status::Done));
}

#[gpui::test]
fn a_late_reachability_probe_does_not_mutate_an_ended_council(cx: &mut TestAppContext) {
    use std::sync::{Arc, Mutex, mpsc};

    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", "fake: say no-done");
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Arc::new(Mutex::new(release_rx));
    cx.update(|cx| {
        live::set_reach(cx, move || {
            let _ = entered_tx.send(());
            let _ = release_rx.lock().unwrap().recv();
            false
        });
    });
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |_| entered_rx.try_recv().is_ok());
    p.update(cx, |p, cx| p.cancel(cx));
    ended(&p, cx);
    let count = p.read_with(cx, |p, _| p.events().len());
    release_tx.send(()).unwrap();
    wait_for(cx, LONG, crate::blocking::idle);
    cx.run_until_parked();
    p.read_with(cx, |p, _| {
        assert!(p.offline.is_none(), "offline mutated after end");
        assert_eq!(p.events().len(), count, "{:?}", p.events());
        assert!(matches!(
            p.events().last(),
            Some((_, record::Event::RunEnded(End::Cancelled)))
        ));
    });
}

#[gpui::test]
fn a_resumed_participant_gets_its_brief_once_and_records_its_lenses(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    marks::change(&f.core, |c| c.cap = Some(2)).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(2));
    mode(&f, "review", &["find"], &["f1", "f2", "f3"]);
    role(&f, "f1", &format!("fake: wait go1;{}", done()));
    role(
        &f,
        "f2",
        &format!(
            "fake: wait go2;first lim fail 429 rate limit exceeded;{}\nfake-resume: {}",
            done(),
            done()
        ),
    );
    role(&f, "f3", &format!("fake: {}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        ["f1", "f2"].iter().all(|name| {
            p.live
                .iter()
                .find(|l| l.name == *name)
                .and_then(|l| l.session.as_ref())
                .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
        })
    });
    let cfg = f.dir.path().join("claude-config");
    std::fs::write(
        cfg.join("fake.json"),
        json!({"init_wait": "init_go"}).to_string(),
    )
    .unwrap();
    std::fs::write(cfg.join("go1"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.iter().any(|l| {
            l.name == "f3"
                && l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Starting)
        })
    });
    marks::change(&f.core, |c| c.cap = Some(1)).unwrap();
    cx.update(crate::settings::refresh);
    wait_for(cx, LONG, |cx| live::limits(cx).cap == Some(1));
    std::fs::write(cfg.join("go2"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        let p = p.read(cx);
        p.state.paused.is_some() && !p.live[1].prompted
    });
    std::fs::write(cfg.join("init_go"), "").unwrap();
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.iter().any(|l| {
            l.name == "f3"
                && l.session.as_ref().is_some_and(|s| {
                    let s = s.read(cx);
                    s.state == crate::session::State::Idle && s.id.is_some()
                })
        })
    });
    cx.run_until_parked();
    clock::pass(cx, Duration::from_secs(5 * 60 + 10));
    let s = ended(&p, cx);

    let f3 = s.participants.iter().find(|x| x.name == "f3").unwrap();
    assert_eq!(
        (f3.status, f3.attempt),
        (Status::Done, 1),
        "{:?}",
        s.timeline
    );

    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let ptr = record_dir(&f, &task, &run).join("transcripts/f2");
    wait_for(cx, LONG, |_| ptr.is_file());
    let f2_sid = std::fs::read_to_string(&ptr).unwrap().trim().to_string();
    let transcript = walk(&cfg.join("projects"))
        .into_iter()
        .find(|p| p.file_stem().and_then(|s| s.to_str()) == Some(&f2_sid))
        .unwrap();
    let prompts: Vec<String> = std::fs::read_to_string(&transcript)
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|v| v["type"] == "user")
        .filter_map(|v| v["message"]["content"].as_str().map(String::from))
        .collect();
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    assert!(prompts[0].contains("Review it."), "{}", prompts[0]);
    assert!(
        prompts[1].contains("You were interrupted.") && !prompts[1].contains("Review it."),
        "second prompt repeated brief: {}",
        prompts[1]
    );

    for name in ["f1", "f2", "f3"] {
        let part = s.participants.iter().find(|x| x.name == name).unwrap();
        assert_eq!(part.lenses, [name], "{part:?}");
    }
    let records = std::collections::BTreeMap::from([(("feat".to_string(), run), s)]);
    let stats = detached_core::council::stats::stats(&records);
    for name in ["f1", "f2", "f3"] {
        let key = (detached_core::council::stats::By::Lens, name.into());
        assert!(stats.get(&key).is_some_and(|r| r.tokens > 0), "{stats:?}");
    }
}

#[gpui::test]
fn dropped_verifiers_keep_tokens_and_runtime_notes_persist_on_replay(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    let dir = f.core.config_dir.join("modes");
    std::fs::create_dir_all(&dir).unwrap();
    let text = "+++\ngraph = [\"find\", \"verify\"]\nverifiers = [\"opus\"]\n\
        [[seat]]\nrole = \"f1\"\nmodel = \"opus\"\n+++\nReview it.\n";
    std::fs::write(dir.join("review.md"), text).unwrap();
    role(&f, "f1", &format!("fake: {};{}", finding(1, LINE), done()));
    role(
        &f,
        "verifier",
        &format!(
            "fake: first dirty write dirty.txt x;{};{}",
            verdict("f1-1", "confirmed"),
            done()
        ),
    );
    let p = start(&f, "review", cx);
    let s = ended(&p, cx);
    let (task, run) = p.read_with(cx, |p, _| (p.task.clone(), p.run.clone()));
    let replay = State::replay(&record::read(&record_dir(&f, &task, &run)).unwrap());
    let active: u64 = replay.participants.iter().map(|p| p.tokens).sum();
    assert!(replay.dropped_tokens > 0, "{replay:?}");
    assert_eq!(replay.tokens(), active + replay.dropped_tokens);
    assert_eq!(replay.tokens(), s.tokens());
    assert_eq!(replay.run(&task, &run).tokens, replay.tokens());
    assert!(
        replay
            .notes
            .iter()
            .any(|n| n == "cross-model verification unavailable"),
        "{:?}",
        replay.notes
    );
}

#[gpui::test]
fn a_prompt_failure_fails_the_participant_attempt_instead_of_stalling(cx: &mut TestAppContext) {
    let f = boot(cx);
    trust(&f);
    mode(&f, "review", &["find"], &["f1"]);
    role(&f, "f1", &format!("fake: wait go;{}", done()));
    let p = start(&f, "review", cx);
    wait_for(cx, LONG, |cx| {
        p.read(cx).live.first().is_some_and(|l| {
            l.prompted
                && l.session
                    .as_ref()
                    .is_some_and(|s| s.read(cx).state == crate::session::State::Running)
        })
    });
    let session = p.read_with(cx, |p, _| p.live[0].session.clone().unwrap());
    session.update(cx, |s, cx| {
        s.state = crate::session::State::Idle;
        s.fail("The prompt did not reach the agent: closed".into());
        cx.notify();
    });
    wait_for(cx, LONG, |cx| p.read(cx).live[0].attempt == 2);
    std::fs::write(f.dir.path().join("claude-config/go"), "").unwrap();
    let s = ended(&p, cx);
    assert_eq!(
        (s.participants[0].status, s.participants[0].attempt),
        (Status::Done, 2)
    );
}
