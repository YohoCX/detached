use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use gpui::{App, AppContext};
use serde::{Deserialize, Serialize};

use super::{Council, Councils, Phase, Recorded, Stage, Start, State, Status};
use crate::calls::ScopeId;
use crate::resource::{self, Input, On};
use crate::session::resources::Usage;

/// Minimum activity advance before resyncing a running participant's quiet timer to clients.
const QUIET_SYNC: Duration = Duration::from_secs(15);

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Projection {
    runs: BTreeMap<String, Snapshot>,
    history: BTreeMap<String, u64>,
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Patch {
    runs: BTreeMap<String, Option<Snapshot>>,
    history: Vec<String>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Snapshot {
    start: Start,
    task: String,
    phase: Phase,
    graph: Vec<Stage>,
    offline: Option<i64>,
    #[serde(default)]
    waiting_until: bool,
    /// When it goes on by itself; an older host tells only that it does.
    #[serde(default)]
    until: Option<u64>,
    #[serde(default)]
    askers: Vec<String>,
    live: Vec<Participant>,
    tokens: u64,
    notes: Vec<String>,
    offset: usize,
    events: Vec<Recorded>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Participant {
    name: String,
    role: String,
    stage: Stage,
    model: String,
    finding: Option<String>,
    attempt: u32,
    status: Status,
    quiet: Duration,
    activity: Option<(String, Option<Usage>)>,
    /// Host-only timestamp of last activity, omitted from the wire for 0.11.3 compatibility.
    #[serde(skip)]
    last: Option<Instant>,
}

impl Snapshot {
    /// Without what each sign of life moves.
    fn told(&self) -> Self {
        let mut told = self.clone();
        (told.offset, told.events) = (0, vec![]);
        told.live.iter_mut().for_each(|l| {
            l.quiet = Duration::ZERO;
            l.last = None;
        });
        told
    }
}

impl Projection {
    pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Self {
        let now = Council::now(cx);
        Self {
            history: cx
                .global::<Councils>()
                .history
                .get(scope)
                .cloned()
                .unwrap_or_default(),
            runs: super::owners(cx)
                .iter()
                .map(|p| p.read(cx))
                .filter(|p| p.scope() == scope)
                .map(|p| {
                    let snapshot = Snapshot {
                        start: p.start.clone(),
                        task: p.task.clone(),
                        phase: p.phase.clone(),
                        graph: p.graph.clone(),
                        offline: p.offline,
                        waiting_until: p.until.is_some(),
                        until: p.until,
                        askers: p.askers.clone(),
                        live: p
                            .live
                            .iter()
                            .map(|l| {
                                let running =
                                    l.status == Status::Running && p.phase == Phase::Running;
                                Participant {
                                    name: l.name.clone(),
                                    role: l.role.clone(),
                                    stage: l.stage,
                                    model: l.model.clone(),
                                    finding: l.finding.clone(),
                                    attempt: l.attempt,
                                    status: l.status,
                                    activity: l
                                        .activity(cx)
                                        .map(|(entry, sample)| (entry.into(), sample)),
                                    quiet: if running {
                                        Duration::from_secs(
                                            now.saturating_duration_since(l.last).as_secs(),
                                        )
                                    } else {
                                        Duration::ZERO
                                    },
                                    last: running.then_some(l.last),
                                }
                            })
                            .collect(),
                        tokens: p.tokens(cx),
                        notes: p.state.notes.clone(),
                        offset: 0,
                        events: p.events.clone(),
                    };
                    (p.run.clone(), snapshot)
                })
                .collect(),
        }
    }

    pub(crate) fn patch(&self, before: &Self) -> Patch {
        let quiet_synced = |a: &Participant, b: &Participant| match (a.last, b.last) {
            (Some(now), Some(was)) => now.saturating_duration_since(was) < QUIET_SYNC,
            (None, None) => true,
            _ => false,
        };
        let mut runs = BTreeMap::new();
        for (id, run) in &self.runs {
            let old = before.runs.get(id);
            let same = old.is_some_and(|old| {
                old.told() == run.told()
                    && old.events.len() == run.events.len()
                    && old.events.last() == run.events.last()
                    && run
                        .live
                        .iter()
                        .zip(&old.live)
                        .all(|(a, b)| quiet_synced(a, b))
            });
            if same {
                continue;
            }
            let mut update = run.clone();
            if let Some(old) = old.filter(|old| run.events.starts_with(&old.events)) {
                update.offset = old.events.len();
                update.events = update.events.split_off(update.offset);
            }
            runs.insert(id.clone(), Some(update));
        }
        runs.extend(
            before
                .runs
                .keys()
                .filter(|id| !self.runs.contains_key(*id))
                .map(|id| (id.clone(), None)),
        );
        let history = self
            .history
            .iter()
            .filter(|(repo, rev)| before.history.get(*repo) != Some(*rev))
            .map(|(repo, _)| repo.clone())
            .collect();
        Patch { runs, history }
    }

    pub(crate) fn full(self) -> Patch {
        Patch {
            runs: self
                .runs
                .into_iter()
                .map(|(id, run)| (id, Some(run)))
                .collect(),
            history: self.history.into_keys().collect(),
        }
    }
}

impl Patch {
    pub(crate) fn is_empty(&self) -> bool {
        self.runs.is_empty() && self.history.is_empty()
    }

    pub(crate) fn apply(self, scope: &ScopeId, fresh: bool, cx: &mut App) -> bool {
        let current = cx.global::<Councils>().mirrors.get(scope);
        if self.runs.iter().any(|(id, run)| {
            run.as_ref().is_some_and(|run| {
                run.offset != 0
                    && (fresh
                        || current
                            .and_then(|runs| runs.get(id))
                            .is_none_or(|p| p.read(cx).events.len() != run.offset))
            })
        }) {
            return false;
        }
        let mut patch = self.runs;
        if fresh && let Some(current) = current {
            for id in current.keys() {
                patch.entry(id.clone()).or_insert(None);
            }
        }
        for (id, value) in patch {
            let Some(value) = value else {
                if let Some(runs) = cx.global_mut::<Councils>().mirrors.get_mut(scope) {
                    runs.remove(&id);
                }
                continue;
            };
            let existing = cx
                .global::<Councils>()
                .mirrors
                .get(scope)
                .and_then(|runs| runs.get(&id))
                .cloned();
            let run = existing.unwrap_or_else(|| {
                let p = cx.new(|cx| {
                    Council::new(
                        scope.clone(),
                        value.start.clone(),
                        value.task.clone(),
                        id.clone(),
                        cx,
                    )
                });
                let watch = cx.observe(&p, |_, cx| {
                    cx.global_mut::<Councils>();
                });
                p.update(cx, |p, _| p._observe = Some(watch));
                cx.global_mut::<Councils>()
                    .mirrors
                    .entry(scope.clone())
                    .or_default()
                    .insert(id, p.clone());
                p
            });
            run.update(cx, |p, cx| {
                let told = Some(value.told());
                if p.mirrored != told || !value.events.is_empty() {
                    p.mirrored = told;
                    cx.notify();
                }
                p.phase = value.phase;
                p.graph = value.graph;
                p.offline = value.offline;
                p.askers = value.askers;
                p.mirror_tokens = value.tokens;
                let now = Council::now(cx);
                p.until = value.until.or(value.waiting_until.then_some(0));
                p.live = value
                    .live
                    .into_iter()
                    .map(|l| {
                        let mut row = super::live(
                            &l.name,
                            &l.role,
                            l.stage,
                            &l.model,
                            "",
                            Default::default(),
                            String::new(),
                            (l.finding, vec![]),
                            now.checked_sub(l.quiet).unwrap_or(now),
                        );
                        (row.attempt, row.status) = (l.attempt, l.status);
                        row.mirrored_activity = l.activity;
                        row
                    })
                    .collect();
                if value.offset == 0 {
                    p.events.clear();
                    p.state = State::default();
                }
                for (at, event) in &value.events {
                    p.state.apply(*at, event);
                }
                p.events.extend(value.events);
                p.state.notes = value.notes;
            });
        }
        if !self.history.is_empty() {
            let inputs = self.history.into_iter().map(On::CouncilHistory).collect();
            resource::input(cx, Input::Scoped(scope, &inputs));
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use detached_core::council::record::Event;
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn a_wake_without_change_sends_an_empty_patch(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        let scope = ScopeId::local("ws".into());
        let council = cx.update(|cx| {
            let now = Council::now(cx);
            let run = cx.new(|cx| {
                let mut c = Council::new(
                    scope.clone(),
                    Start::default(),
                    "task".into(),
                    "run-1".into(),
                    cx,
                );
                c.phase = Phase::Running;
                let mut row = super::super::live(
                    "a",
                    "critic",
                    Stage::Find,
                    "m",
                    "",
                    PathBuf::new(),
                    String::new(),
                    (None, vec![]),
                    now,
                );
                row.status = Status::Running;
                c.live.push(row);
                c
            });
            cx.global_mut::<Councils>().all.push(run.clone());
            run
        });

        let before = cx.read(|cx| Projection::capture(&scope, cx));
        cx.executor().advance_clock(Duration::from_secs(1));
        let after = cx.read(|cx| Projection::capture(&scope, cx));
        assert!(
            after.patch(&before).is_empty(),
            "a wake without a state change should send an empty patch"
        );

        cx.executor().advance_clock(Duration::from_secs(59));
        let at_minute = cx.read(|cx| Projection::capture(&scope, cx));
        assert!(
            at_minute.runs["run-1"].live[0].quiet >= Duration::from_secs(60),
            "quiet duration must still reach 60s on time"
        );
        assert!(
            at_minute.patch(&before).is_empty(),
            "idle quiet drift alone should not send a patch"
        );

        cx.update(|cx| {
            let now = Council::now(cx);
            council.update(cx, |c, _| c.live[0].last = now);
        });
        let active = cx.read(|cx| Projection::capture(&scope, cx));
        assert!(
            !active.patch(&at_minute).is_empty(),
            "activity after being quiet must resync the client's quiet timer"
        );
        assert_eq!(active.runs["run-1"].live[0].quiet, Duration::ZERO);

        cx.executor().advance_clock(Duration::from_secs(1));
        cx.update(|cx| {
            let now = Council::now(cx);
            council.update(cx, |c, _| c.live[0].last = now);
        });
        let burst = cx.read(|cx| Projection::capture(&scope, cx));
        assert!(
            burst.patch(&active).is_empty(),
            "rapid streaming activity within QUIET_SYNC should not spam patches"
        );

        cx.update(|cx| {
            council.update(cx, |c, _| {
                c.events.push((
                    1,
                    Event::Asker {
                        session: "s1".into(),
                    },
                ));
            });
        });
        let with_one = cx.read(|cx| Projection::capture(&scope, cx));
        let first_patch = with_one.patch(&burst);
        assert!(!first_patch.is_empty());
        assert_eq!(first_patch.runs["run-1"].as_ref().unwrap().offset, 0);
        assert_eq!(first_patch.runs["run-1"].as_ref().unwrap().events.len(), 1);

        cx.update(|cx| {
            council.update(cx, |c, _| {
                c.events.push((
                    2,
                    Event::Asker {
                        session: "s2".into(),
                    },
                ));
            });
        });
        let with_two = cx.read(|cx| Projection::capture(&scope, cx));
        let second_patch = with_two.patch(&with_one);
        assert!(!second_patch.is_empty());
        assert_eq!(second_patch.runs["run-1"].as_ref().unwrap().offset, 1);
        assert_eq!(second_patch.runs["run-1"].as_ref().unwrap().events.len(), 1);
    }
}
