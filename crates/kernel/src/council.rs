use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

use detached_core::council::record::{self, End, Of, State};
use detached_core::council::run::Start;
use detached_core::council::track::{self, Fate, Track};
use detached_core::council::{self, Counts, Fix, Run, Thread, fix, run};
use detached_core::{error::Result, state::AppState};
use gpui::{App, Entity};
use serde::{Deserialize, Serialize};

use crate::calls::{Scope, ScopeId};
use crate::resource::{self, Input, On, Policy, Resource};
use crate::waiting::FixReview;
use crate::workspace::{View, Workspace};

pub mod fixes;
pub mod launch;
pub mod live;
pub mod owner;

#[derive(Serialize, Deserialize)]
pub struct Rounds {
    pub runs: Vec<Run>,
    pub errors: Vec<String>,
    pub tasks: BTreeMap<String, Task>,
    /// Live runs' records as they replay, by task and run.
    #[serde(with = "by_pair")]
    pub records: BTreeMap<(String, String), State>,
}

#[derive(Serialize, Deserialize)]
pub struct Task {
    pub rounds: Vec<String>,
    pub counts: Vec<Counts>,
    pub threads: Vec<Thread>,
    pub fixes: Vec<Option<Fix>>,
    /// A task of live runs: its threads by fingerprint, their dispositions and the loop.
    pub track: Option<Track>,
    /// Its subject is trusted as it is now, so its findings can be fixed.
    pub trusted: bool,
    /// Why its subject cannot be read as it is now: its branch is gone, say.
    pub unread: Option<String>,
    /// A repo or workspace mark covers its repo.
    pub marked: bool,
    /// A finding is fix ready and the subject's head moved since the latest round.
    pub due: bool,
    /// Each Fix of its findings, by run and finding.
    #[serde(with = "by_pair")]
    pub fixing: BTreeMap<(String, String), FixState>,
}

/// A Fix as git and the records say.
#[derive(Serialize, Deserialize)]
pub struct FixState {
    /// Its commits, newest first: sha, author and subject.
    pub commits: Vec<[String; 3]>,
    /// The diff of the hook files it changed.
    pub hooks: String,
    pub check: Option<Check>,
    /// Uncommitted files left in the Fix's worktree.
    #[serde(default)]
    pub dirty: usize,
}

/// A Fix's latest re-check.
#[derive(Serialize, Deserialize)]
pub struct Check {
    pub task: String,
    pub run: String,
    /// Its record exists: it started.
    pub recorded: bool,
    /// Once it ended, whether it passed.
    pub passed: Option<bool>,
}

fn repo_key<'a, 'p>(w: View<'a>, scope: &ScopeId, path: &'p str) -> &'p str
where
    'a: 'p,
{
    if scope.is_local() {
        w.local_key(path)
    } else {
        w.path_key_in(scope, path)
    }
}

impl Rounds {
    pub(crate) fn ready_fixes<'a>(
        &'a self,
        scope: &'a ScopeId,
        repo: &'a str,
        cx: &'a App,
    ) -> impl Iterator<Item = (&'a str, &'a str, &'a str, &'a str, FixReview)> + 'a {
        let w = Workspace::get(cx);
        let want = repo_key(w, scope, repo);
        self.tasks.iter().flat_map(move |(task, entry)| {
            entry.track.iter().flat_map(move |track| {
                track
                    .threads
                    .iter()
                    .filter(|t| t.fate == Fate::FixReady)
                    .flat_map(move |thread| {
                        thread
                            .standing(&track.rounds)
                            .filter_map(move |(round, finding)| {
                                let state = self.records.get(&(task.clone(), round.into()))?;
                                let fix = state.fixes.get(finding)?;
                                let subject = &state.started.as_ref()?.subject;
                                if fix.merged
                                    || fix.discarded
                                    || repo_key(w, scope, &subject.repo) != want
                                {
                                    return None;
                                }
                                let status = entry.fixing.get(&(round.into(), finding.into()))?;
                                let check = status.check.as_ref()?;
                                let [head, _, _] = status.commits.first()?;
                                if check.passed != Some(true)
                                    || fixes::busy(&[repo, task, round, finding].into(), cx)
                                {
                                    return None;
                                }
                                Some((
                                    task.as_str(),
                                    round,
                                    finding,
                                    thread.title.as_str(),
                                    FixReview {
                                        branch: fix.branch.clone(),
                                        head: head.clone(),
                                        mergeable: !subject.remote,
                                        oldest: status
                                            .commits
                                            .last()
                                            .map(|[sha, ..]| sha.clone())
                                            .filter(|sha| sha != head),
                                        file: state.found(finding).map(|f| f.finding.file.clone()),
                                    },
                                ))
                            })
                    })
            })
        })
    }

    /// Open findings of the latest settled round of each Council that the person started.
    pub(crate) fn owner_findings<'a>(
        &'a self,
        scope: &'a ScopeId,
        repo: &'a str,
        cx: &'a App,
    ) -> impl Iterator<Item = (&'a str, &'a str, usize, &'a str)> + 'a {
        let w = Workspace::get(cx);
        let want = repo_key(w, scope, repo);
        self.tasks.iter().filter_map(move |(task, entry)| {
            let track = entry.track.as_ref()?;
            let mut count = 0usize;
            let mut latest: Option<(usize, &str, &str)> = None;
            for thread in &track.threads {
                let found = thread.standing(&track.rounds).find(|(round, _)| {
                    self.records
                        .get(&(task.clone(), (*round).into()))
                        .and_then(|s| s.ended.as_ref().and(s.started.as_ref()).map(|st| (s, st)))
                        .is_some_and(|(s, started)| {
                            s.askers.is_empty()
                                && started.ask.is_none()
                                && repo_key(w, scope, &started.subject.repo) == want
                        })
                });
                let Some((round, id)) = found else {
                    continue;
                };
                let idx = track.rounds.iter().position(|r| r == round).unwrap_or(0);
                count += 1;
                if latest.is_none_or(|(at, ..)| idx > at) {
                    latest = Some((idx, round, id));
                }
            }
            let (_, round, first) = latest?;
            Some((task.as_str(), round, count, first))
        })
    }

    /// The next round of a live task: a gate on its subject, carrying the owner's trust choice,
    /// person-set budget and who was chosen from the round before.
    pub fn next(&self, task: &str) -> Option<Start> {
        let runs = self.records.iter().filter(|((t, _), _)| t == task);
        let last = runs.max_by_key(|((_, run), s)| (s.at, run.clone()))?.1;
        let started = last.started.as_ref()?;
        let s = &started.subject;
        if matches!(
            s.of,
            Of::Issue { .. } | Of::Document { .. } | Of::Question { .. }
        ) {
            return None;
        }
        Some(Start {
            mode: "gate".into(),
            untrusted: started.untrusted,
            budget: started.budget.filter(|_| started.ask.is_none()),
            codex: started.codex,
            who: started.who.clone(),
            ..run::again(s)
        })
    }

    /// Mean tokens of the repo's earlier finished runs of `mode`.
    pub fn estimate(&self, mode: &str) -> Option<u64> {
        let runs = self.records.values().filter(|s| {
            s.started.as_ref().is_some_and(|x| x.mode == mode)
                && matches!(s.ended, Some(End::Done { .. }))
        });
        let tokens: Vec<u64> = runs.map(State::tokens).collect();
        (!tokens.is_empty()).then(|| tokens.iter().sum::<u64>() / tokens.len() as u64)
    }

    pub fn belongs_to(
        &self,
        task: &str,
        round: &str,
        checkout: &str,
        session: Option<&str>,
        cx: &App,
    ) -> bool {
        let w = Workspace::get(cx);
        self.belongs_to_with(task, round, checkout, session, |p| w.path_key(p))
    }

    pub fn belongs_to_with<'a>(
        &'a self,
        task: &str,
        round: &str,
        checkout: &'a str,
        session: Option<&str>,
        norm: impl Fn(&'a str) -> &'a str,
    ) -> bool {
        let Some(started) = self
            .records
            .get(&(task.to_owned(), round.to_owned()))
            .and_then(|s| s.started.as_ref())
        else {
            return false;
        };
        if let (Some(rec), Some(want)) = (started.session.as_deref(), session)
            && rec != want
        {
            return false;
        }
        norm(&started.subject.repo) == norm(checkout)
    }
}

pub fn rounds(cx: &mut App, repo: &str) -> Entity<Resource<Rounds>> {
    rounds_view(cx, repo, false)
}

pub fn rounds_view(cx: &mut App, repo: &str, read_only: bool) -> Entity<Resource<Rounds>> {
    rounds_in(cx, Workspace::get(cx).scope().clone(), repo, read_only)
}

pub fn loaded_rounds<'a>(cx: &'a App, repo: &str) -> Option<&'a Rounds> {
    loaded_rounds_in(cx, Workspace::get(cx).scope_id(), repo)
}

/// Shared history key: a worktree shares its listed main repository's Council records.
pub(crate) fn history_repo(cx: &App, scope: &ScopeId, repo: &str) -> String {
    let w = Workspace::get(cx);
    let main = w.main_repo_in(scope, repo);
    if w.repos_in(scope)
        .iter()
        .any(|r| w.path_key_in(scope, &r.path) == main)
    {
        main.to_owned()
    } else {
        w.path_key_in(scope, repo).to_owned()
    }
}

pub(crate) fn loaded_rounds_in<'a>(cx: &'a App, scope: &ScopeId, repo: &str) -> Option<&'a Rounds> {
    let repo = history_repo(cx, scope, repo);
    let rounds = resource::find_named::<Rounds>(cx, scope, &format!("council.false\0{repo}"))?;
    let value = rounds.read(cx);
    value.value.as_ref().filter(|_| value.error.is_none())
}

pub fn rounds_in(
    cx: &mut App,
    scope: Scope,
    repo: &str,
    read_only: bool,
) -> Entity<Resource<Rounds>> {
    let repo = history_repo(cx, scope.id(), repo);
    let fresh_for = (!scope.id().is_local()).then_some(Duration::from_secs(30));
    resource::named_for_view(
        cx,
        scope,
        format!("council.{read_only}\0{repo}"),
        Policy {
            fresh_for,
            poll: None,
        },
        vec![On::Refs(repo.clone()), On::CouncilHistory(repo.clone())],
        move |scope, cx| scope.council_history(cx, repo.clone(), read_only),
    )
}

pub(crate) fn history(core: &AppState, repo: &str, read_only: bool) -> Result<Rounds> {
    let mut rounds = council::for_repo(core, repo)?;
    let mut records = BTreeMap::new();
    for (task, run, dir) in run::records_view(core, Path::new(repo), read_only)? {
        match record::read(&dir) {
            Ok(events) => {
                let state = State::replay(&events);
                rounds.runs.push(state.run(&task, &run));
                records.insert((task, run), state);
            }
            Err(e) => rounds.errors.push(format!("{task}/{run}: {e}")),
        }
    }
    let (env, path) = (core.env(), Path::new(repo));
    let ready = fix::ready(&env, path, &records);
    let mut tasks = BTreeMap::new();
    let mut live: BTreeMap<&str, Vec<(&str, &State)>> = BTreeMap::new();
    for ((task, run), s) in &records {
        live.entry(task).or_default().push((run, s));
    }
    for (task, mut runs) in live {
        runs.sort_by(|a, b| (a.1.at, a.0).cmp(&(b.1.at, b.0)));
        let track = track::track(&runs, &ready);
        let mut counts = vec![];
        for (round, _) in &runs {
            let one = |r: &&mut Run| r.task == task && r.round == *round;
            let run = rounds.runs.iter_mut().find(one);
            counts.extend(run.map(|r| {
                track.apply(r);
                r.counts()
            }));
        }
        let head = |s: &State| {
            s.started
                .as_ref()
                .map_or(String::new(), |s| s.subject.head_sha.clone())
        };
        let fixes = (runs.windows(2))
            .map(|w| format!("git diff {}..{}", head(w[0].1), head(w[1].1)))
            .map(|range| council::fix(core, repo, &range));
        let waits = track.threads.iter().any(|t| t.fate == Fate::FixReady);
        let last = runs.last().and_then(|(_, s)| s.started.as_ref());
        // Checking whether it moved costs an MR a forge request.
        let now = last.map(|s| fix::now(core, &s.subject, waits));
        let (trusted, moved) = match &now {
            Some(Ok(t)) => *t,
            _ => (false, false),
        };
        let mut fixing = BTreeMap::new();
        for (run, s) in &runs {
            for (id, f) in &s.fixes {
                let key = format!("{run}/{id}");
                let commits = fix::commits(&env, path, &f.base, &f.branch).unwrap_or_default();
                let check = f.recheck.as_ref().map(|r| {
                    let task = run::task(&f.branch);
                    let c = records.get(&(task.clone(), r.clone()));
                    let ended = c.is_some_and(|c| c.ended.is_some());
                    let current = c
                        .and_then(|c| c.started.as_ref())
                        .zip(commits.first())
                        .is_some_and(|(start, commit)| start.subject.head_sha == commit[0]);
                    Check {
                        recorded: c.is_some(),
                        passed: ended.then(|| current && ready.contains(&key)),
                        task,
                        run: r.clone(),
                    }
                });
                let state = FixState {
                    commits,
                    hooks: fix::hooks(&env, path, &f.base, &f.branch).unwrap_or_default(),
                    check,
                    dirty: fix_dirty(&env, f),
                };
                fixing.insert((run.to_string(), id.clone()), state);
            }
        }
        tasks.insert(
            task.to_string(),
            Task {
                rounds: track.rounds.clone(),
                counts,
                threads: vec![],
                fixes: std::iter::once(None).chain(fixes).collect(),
                due: moved && waits,
                track: Some(track),
                trusted,
                unread: now.and_then(|n| n.err()).map(|e| e.to_string()),
                marked: detached_core::council::marks::covers(core, repo),
                fixing,
            },
        );
    }
    for run in &rounds.runs {
        tasks.entry(run.task.clone()).or_insert_with(|| {
            let task = council::task(&rounds.runs, &run.task);
            Task {
                fixes: task
                    .rounds
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        (i > 0)
                            .then(|| council::fix(core, repo, &r.scope))
                            .flatten()
                    })
                    .collect(),
                rounds: task.rounds.iter().map(|r| r.round.clone()).collect(),
                counts: task.counts,
                threads: task.threads,
                track: None,
                trusted: false,
                unread: None,
                marked: false,
                due: false,
                fixing: BTreeMap::new(),
            }
        });
    }
    Ok(Rounds {
        runs: rounds.runs,
        errors: rounds.errors,
        tasks,
        records,
    })
}

fn fix_dirty(env: &detached_core::env::Env, f: &record::Fixing) -> usize {
    if !f.merged && !f.discarded && Path::new(&f.tree).is_dir() {
        detached_core::git::status::status(env, Path::new(&f.tree)).map_or(0, |st| st.changes.len())
    } else {
        0
    }
}

pub fn refresh(cx: &mut App, repo: &str) {
    let scope = Workspace::get(cx).local_id().clone();
    refresh_in(cx, &scope, repo);
}

fn refresh_in(cx: &mut App, scope: &ScopeId, repo: &str) {
    let hist = history_repo(cx, scope, repo);
    let main = Workspace::get(cx).main_repo_in(scope, repo).to_owned();
    let mut scopes = HashSet::from([scope.clone()]);
    if scope.is_local() {
        let waiting = crate::waiting::Waiting::get(cx);
        for path in [repo, hist.as_str(), main.as_str()] {
            scopes.extend(
                waiting
                    .workspaces_of(scope, path, cx)
                    .into_iter()
                    .map(ScopeId::local),
            );
        }
    }
    for scope in scopes {
        let path = Workspace::get(cx).path_key_in(&scope, repo).to_owned();
        let paths = BTreeSet::from([
            path,
            history_repo(cx, &scope, repo),
            hist.clone(),
            main.clone(),
        ]);
        for path in &paths {
            live::history_changed(cx, &scope, path);
        }
        let inputs = paths.into_iter().map(On::CouncilHistory).collect();
        resource::input(cx, Input::Scoped(&scope, &inputs));
    }
}

mod by_pair {
    use super::*;
    use serde::{Deserializer, Serializer};

    type Key = (String, String);

    pub(super) fn serialize<T: Serialize, S: Serializer>(
        map: &BTreeMap<Key, T>,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        s.collect_seq(map)
    }

    pub(super) fn deserialize<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<BTreeMap<Key, T>, D::Error> {
        Ok(Vec::<(Key, T)>::deserialize(d)?.into_iter().collect())
    }
}

#[cfg(test)]
mod scoping_tests {
    use super::*;
    use detached_core::council::record::{Event, Started, Subject};

    fn started_in(repo: &str, mode: &str, of: Of, session: Option<&str>) -> Started {
        Started {
            subject: Subject {
                repo: repo.into(),
                branch: "feat".into(),
                remote: false,
                base: "main".into(),
                base_sha: "a".into(),
                head_sha: "b".into(),
                of,
            },
            mode: mode.into(),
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
            session: session.map(str::to_owned),
            who: Default::default(),
        }
    }

    fn rounds_with(repo: &str, session: Option<&str>) -> Rounds {
        let started = started_in(repo, "review", Of::Branch, session);
        let state = State::replay(&[(1, Event::RunStarted(Box::new(started)))]);
        Rounds {
            runs: vec![],
            errors: vec![],
            tasks: BTreeMap::new(),
            records: [(("t".into(), "r1".into()), state)].into(),
        }
    }

    #[test]
    fn belongs_to_scopes_by_checkout_and_session() {
        let same = rounds_with("/wt/live/api", Some("s-live"));
        assert!(same.belongs_to_with("t", "r1", "/wt/live/api", Some("s-live"), |p| p));
        assert!(!same.belongs_to_with("t", "r1", "/wt/live/api", Some("s-other"), |p| p));
        assert!(!same.belongs_to_with("t", "r1", "/wt/other/api", Some("s-live"), |p| p));

        let legacy = rounds_with("/wt/archived/api", None);
        assert!(legacy.belongs_to_with("t", "r1", "/wt/archived/api", Some("s-old"), |p| p));
        assert!(!legacy.belongs_to_with("t", "r1", "/wt/live/api", Some("s-live"), |p| p));
    }

    #[test]
    fn next_round_keeps_budget_only_when_the_person_set_it() {
        let with = |budget: Option<u64>, ask: Option<detached_core::council::run::Ask>| {
            let mut r = rounds_with("/wt/api", None);
            let s = r.records.get_mut(&("t".into(), "r1".into())).unwrap();
            let started = s.started.as_mut().unwrap();
            started.budget = budget;
            started.ask = ask;
            r
        };
        let person = with(Some(500_000), None);
        assert_eq!(person.next("t").unwrap().budget, Some(500_000));
        let agent = with(
            Some(1_500_000),
            Some(detached_core::council::run::Ask {
                intent: "gate".into(),
                focus: "bugs".into(),
                criteria: None,
                paths: vec![],
            }),
        );
        assert_eq!(agent.next("t").unwrap().budget, None);
    }

    fn round_state(
        repo: &str,
        mode: &str,
        of: Of,
        has_finding: bool,
        verified: bool,
        end: Option<End>,
    ) -> State {
        use detached_core::council::mode::Stage;
        use detached_core::host::{Class, Finding, Judged, Severity, Verdict};

        let mut events = vec![
            (
                1,
                Event::RunStarted(Box::new(started_in(repo, mode, of, None))),
            ),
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
        if has_finding {
            let f = Finding {
                severity: Severity::Major,
                class: Class::Correctness,
                title: "bug".into(),
                body: "b".into(),
                fix: None,
                file: "a.rs".into(),
                line: 2,
                end_line: Some(2),
                quote: "x".into(),
                lenses: vec!["bugs".into()],
            };
            events.push((
                3,
                Event::Finding {
                    participant: "f1".into(),
                    id: "f1-1".into(),
                    finding: f,
                    unverified: None,
                },
            ));
            if verified {
                let verdict = Verdict {
                    finding: "f1-1".into(),
                    verdict: Judged::Confirmed,
                    quote: "x".into(),
                    body: None,
                    same_as: None,
                };
                events.push((
                    4,
                    Event::Verdict {
                        participant: "v1".into(),
                        model: "sonnet".into(),
                        verdict,
                        earlier: vec![],
                    },
                ));
            }
        }
        if let Some(end) = end {
            if matches!(end, End::Done { .. }) {
                events.push((
                    5,
                    Event::Reported {
                        participant: "f1".into(),
                        nothing_found: !has_finding,
                        note: None,
                    },
                ));
            }
            events.push((6, Event::RunEnded(end)));
        }
        State::replay(&events)
    }

    fn tracked_rounds(task: &str, states: Vec<(&str, State)>) -> Rounds {
        let refs: Vec<(&str, &State)> = states.iter().map(|(r, s)| (*r, s)).collect();
        let entry = Task {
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
        let records = states
            .into_iter()
            .map(|(r, s)| ((task.into(), r.into()), s))
            .collect();
        Rounds {
            runs: vec![],
            errors: vec![],
            tasks: [(task.into(), entry)].into(),
            records,
        }
    }

    #[gpui::test]
    fn owner_findings_keep_prior_open_rounds_and_skip_triage_and_debate_facts(
        cx: &mut gpui::TestAppContext,
    ) {
        let _dir = crate::boot(cx);
        let repo = "/wt/api";
        let done = Some(End::Done { gate: None });
        let r1 = round_state(repo, "review", Of::Branch, true, true, done.clone());
        for (label, end) in [
            ("cancelled", Some(End::Cancelled)),
            (
                "failed",
                Some(End::Failed {
                    reason: "boom".into(),
                }),
            ),
            ("running", None),
            ("omitted", done.clone()),
        ] {
            let r2 = round_state(repo, "review", Of::Branch, false, false, end);
            let rounds = tracked_rounds("feat", vec![("r1", r1.clone()), ("r2", r2)]);
            cx.read(|cx| {
                let scope = Workspace::get(cx).scope_id();
                let got: Vec<_> = rounds.owner_findings(scope, repo, cx).collect();
                assert_eq!(got, vec![("feat", "r1", 1, "f1-1")], "after {label} round");
            });
        }
        let issue = Of::Issue {
            number: 7,
            title: String::new(),
            author: String::new(),
            url: String::new(),
        };
        let question = Of::Question {
            text: "Why?".into(),
        };
        for (mode, of) in [("triage", issue), ("dialectic", question)] {
            let s = round_state(repo, mode, of, true, false, done.clone());
            let rounds = tracked_rounds(mode, vec![("r1", s)]);
            cx.read(|cx| {
                let scope = Workspace::get(cx).scope_id();
                let got: Vec<_> = rounds.owner_findings(scope, repo, cx).collect();
                assert!(
                    got.is_empty(),
                    "{mode} neutral facts must not wait: {got:?}"
                );
            });
        }
    }

    #[gpui::test]
    fn owner_findings_match_symlink_aliases_across_local_workspaces_and_remote_windows(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::collections::HashMap;

        let _dir = crate::boot(cx);
        let (real, link) = ("/real/api", "/link/api");
        let ws1 = ScopeId::local("ws1".into());
        let ws2 = ScopeId::local("ws2".into());
        let remote = Scope::remote("home".into(), "office".into(), || async {
            Err(detached_core::error::Error::Other("offline".into()))
        });
        let remote_id = remote.id().clone();
        cx.update(|cx| {
            let list1 = crate::invalidate::RepoList {
                repos: vec![detached_core::types::RepoInfo::at(real)],
                aliases: HashMap::new(),
                missing_excluded: HashSet::new(),
            };
            let list2 = crate::invalidate::RepoList {
                repos: vec![detached_core::types::RepoInfo::at(link)],
                aliases: HashMap::from([(link.to_owned(), real.to_owned())]),
                missing_excluded: HashSet::new(),
            };
            crate::workspace::list(&ws1, list1, None, cx);
            crate::workspace::list(&ws2, list2, None, cx);
            Workspace::global(cx).update(cx, |w, cx| w.open_scope(remote, cx));
        });
        let done = Some(End::Done { gate: None });
        for started_at in [link, real] {
            let r1 = round_state(started_at, "review", Of::Branch, true, true, done.clone());
            let rounds = tracked_rounds("feat", vec![("r1", r1)]);
            cx.read(|cx| {
                assert!(!Workspace::get(cx).scope_id().is_local());
                for (scope, repo) in [(&ws1, real), (&ws2, link)] {
                    let got: Vec<_> = rounds.owner_findings(scope, repo, cx).collect();
                    assert_eq!(
                        got,
                        vec![("feat", "r1", 1, "f1-1")],
                        "{started_at} -> {repo}"
                    );
                }
                assert_eq!(repo_key(Workspace::get(cx), &remote_id, link), link);
            });
        }
    }
}

#[cfg(test)]
mod tests;
