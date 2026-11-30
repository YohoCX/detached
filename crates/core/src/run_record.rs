use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::backend::{Limit, StopReason};
use crate::error::{Error, Result};
use crate::sessions::plan_loop::StepReport;
use crate::state::AppState;
use crate::store::{self, RepoStore};

pub const MIN_ESTIMATE_RUNS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub items: u32,
    pub files: u32,
    pub repos: u32,
    pub owner_decisions: u32,
    pub fits_context: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Estimate {
    pub samples: usize,
    pub duration_ms: Option<u64>,
    pub limit_share: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LimitShare {
    pub window: String,
    pub percent: f64,
    pub resets_at_ms: u64,
}

impl LimitShare {
    pub fn between(before: &[Limit], after: &[Limit]) -> Vec<Self> {
        after
            .iter()
            .filter_map(|end| {
                let resets_at_ms = end.resets?;
                let start = before
                    .iter()
                    .find(|l| l.name == end.name && l.resets == Some(resets_at_ms))?;
                let percent = end.used - start.used;
                (percent.is_finite() && percent >= 0.).then(|| Self {
                    window: end.name.clone(),
                    percent,
                    resets_at_ms,
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metrics {
    pub model: Option<String>,
    pub tokens: Option<(u64, u64)>,
    pub duration_ms: u64,
    pub limit_share: Vec<LimitShare>,
}

impl Metrics {
    pub fn total_tokens(&self) -> u64 {
        self.tokens.map_or(0, |(i, o)| i.saturating_add(o))
    }

    pub fn add_turn(&mut self, turn: &Self) {
        if turn.model.is_some() {
            self.model.clone_from(&turn.model);
        }
        if let Some((i, o)) = turn.tokens {
            let (input, output) = self.tokens.unwrap_or_default();
            self.tokens = Some((input.saturating_add(i), output.saturating_add(o)));
        }
        self.duration_ms = self.duration_ms.saturating_add(turn.duration_ms);
        for share in &turn.limit_share {
            if let Some(total) = self.limit_share.iter_mut().find(|s| {
                s.window == share.window && s.resets_at_ms == share.resets_at_ms
            }) {
                total.percent += share.percent;
            } else {
                self.limit_share.push(share.clone());
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnRecord {
    pub id: String,
    pub session: String,
    pub provider: String,
    pub finished_at_ms: i64,
    pub metrics: Metrics,
    pub outcome: TurnOutcome,
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Stopped(StopReason),
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    pub id: String,
    pub finished_at_ms: i64,
    pub metrics: Metrics,
    pub gate: Option<GateResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<PlanStep>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlanStep {
    pub plan: String,
    pub index: usize,
    pub item: String,
    pub branch: String,
    pub base_sha: String,
    pub worker: Option<String>,
    pub attempts: usize,
    pub report: Option<StepReport>,
    pub failure: Option<String>,
    pub log_id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateResult {
    Passed,
    Failed,
}

pub struct Store(PathBuf);

impl Store {
    pub fn open(core: &AppState, cwd: &Path) -> Result<Self> {
        let root = match RepoStore::open(core, cwd) {
            Ok(repo) => repo.local,
            Err(Error::Git { .. }) => store::real_root(&core.data_dir)?,
            Err(e) => return Err(e),
        };
        Ok(Self(root.join("runs")))
    }

    pub fn save_turn(&self, turn: &TurnRecord) -> Result<()> {
        self.save("turns", &turn.id, turn)
    }

    pub fn save_step(&self, step: &StepRecord) -> Result<()> {
        self.save("steps", &step.id, step)
    }

    pub fn turns(&self) -> Result<Vec<TurnRecord>> {
        let mut records: Vec<TurnRecord> = self.read("turns")?;
        records.sort_by(|a, b| (a.finished_at_ms, &a.id).cmp(&(b.finished_at_ms, &b.id)));
        Ok(records)
    }

    pub fn steps(&self) -> Result<Vec<StepRecord>> {
        let mut records: Vec<StepRecord> = self.read("steps")?;
        records.sort_by(|a, b| (a.finished_at_ms, &a.id).cmp(&(b.finished_at_ms, &b.id)));
        Ok(records)
    }

    pub fn estimate(
        &self,
        scope: Scope,
        provider: &str,
        model: &str,
        effort: Option<&str>,
    ) -> Result<Estimate> {
        let mut durations = vec![];
        let mut shares = BTreeMap::<String, Vec<f64>>::new();
        for turn in self.read::<TurnRecord>("turns")? {
            if turn.scope != Some(scope)
                || turn.provider != provider
                || turn.metrics.model.as_deref() != Some(model)
                || turn.effort.as_deref() != effort
                || turn.outcome != TurnOutcome::Stopped(StopReason::EndTurn)
            {
                continue;
            }
            durations.push(turn.metrics.duration_ms);
            let mut seen = BTreeSet::new();
            for share in turn.metrics.limit_share {
                if share.percent.is_finite()
                    && share.percent >= 0.
                    && seen.insert(share.window.clone())
                {
                    shares.entry(share.window).or_default().push(share.percent);
                }
            }
        }
        let samples = durations.len();
        let mut estimate = Estimate {
            samples,
            ..Estimate::default()
        };
        if samples >= MIN_ESTIMATE_RUNS {
            durations.sort_unstable();
            estimate.duration_ms =
                Some(durations[(samples - 1) / 2].midpoint(durations[samples / 2]));
            estimate.limit_share = shares
                .into_iter()
                .filter(|(_, samples)| samples.len() >= MIN_ESTIMATE_RUNS)
                .map(|(window, mut samples)| {
                    samples.sort_unstable_by(f64::total_cmp);
                    let n = samples.len();
                    (window, samples[(n - 1) / 2].midpoint(samples[n / 2]))
                })
                .collect();
        }
        Ok(estimate)
    }

    fn save(&self, kind: &str, id: &str, record: &impl Serialize) -> Result<()> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(Error::Other("Invalid run record id".into()));
        }
        let dir = self.0.join(kind);
        let path = dir.join(format!("run-{id}.json"));
        store::no_links(&path)?;
        fs::create_dir_all(dir)?;
        store::atomic(&path, &serde_json::to_vec(record)?)
    }

    fn read<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let dir = self.0.join(kind);
        store::no_links(&dir)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut records = vec![];
        for entry in entries {
            let entry = entry?;
            let p = entry.path();
            if p.extension().is_some_and(|ext| ext == "json") && entry.file_type()?.is_file() {
                records.push(serde_json::from_slice(&fs::read(p)?)?);
            }
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn shares_require_both_samples_in_the_same_window() {
        let limit = |name: &str, used, resets| Limit {
            name: name.into(),
            used,
            resets,
        };
        let before = [
            limit("5h", 12., Some(1)),
            limit("Week", 41., Some(2)),
            limit("Opus", 8., None),
            limit("Sonnet", 10., Some(3)),
        ];
        let after = [
            limit("5h", 14.5, Some(1)),
            limit("Week", 1., Some(4)),
            limit("Opus", 9., None),
            limit("Sonnet", 9., Some(3)),
        ];
        assert_eq!(
            LimitShare::between(&before, &after),
            [LimitShare {
                window: "5h".into(),
                percent: 2.5,
                resets_at_ms: 1,
            }]
        );
    }

    #[test]
    fn estimates_use_five_matching_completed_runs_per_measurement() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let store = Store::open(&sb.state, &repo).unwrap();
        let scope = Scope {
            items: 1,
            files: 2,
            repos: 1,
            owner_decisions: 0,
            fits_context: true,
        };
        let sample = |n: u64| TurnRecord {
            id: format!("worker-{n}"),
            session: format!("session-{n}"),
            provider: "claude".into(),
            finished_at_ms: n as i64,
            metrics: Metrics {
                model: Some("actual-model".into()),
                duration_ms: n * 1_000,
                limit_share: ["5h", "Week", "Week"]
                    .into_iter()
                    .filter(|w| *w == "5h" || n < MIN_ESTIMATE_RUNS as u64)
                    .map(|window| LimitShare {
                        window: window.into(),
                        percent: n as f64,
                        resets_at_ms: n,
                    })
                    .collect(),
                ..Metrics::default()
            },
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: None,
            scope: Some(scope),
            effort: Some("high".into()),
        };
        let estimate = || {
            store
                .estimate(scope, "claude", "actual-model", Some("high"))
                .unwrap()
        };
        for n in 1..MIN_ESTIMATE_RUNS as u64 {
            store.save_turn(&sample(n)).unwrap();
        }
        for skip in [
            TurnRecord {
                scope: None,
                ..sample(6)
            },
            TurnRecord {
                scope: Some(Scope { files: 3, ..scope }),
                ..sample(7)
            },
            TurnRecord {
                provider: "codex".into(),
                ..sample(8)
            },
            TurnRecord {
                effort: Some("low".into()),
                ..sample(9)
            },
            TurnRecord {
                outcome: TurnOutcome::Interrupted,
                ..sample(10)
            },
        ] {
            store.save_turn(&skip).unwrap();
        }
        let mut other_model = sample(11);
        other_model.metrics.model = Some("other-model".into());
        store.save_turn(&other_model).unwrap();
        let early = estimate();
        assert_eq!(early.samples, 4);
        assert_eq!(early.duration_ms, None);
        assert!(early.limit_share.is_empty());

        store.save_turn(&sample(5)).unwrap();
        let ready = estimate();
        assert_eq!(ready.samples, 5);
        assert_eq!(ready.duration_ms, Some(3_000));
        assert_eq!(ready.limit_share, [("5h".into(), 3.0)].into());
        store.save_turn(&sample(100)).unwrap();
        assert_eq!(estimate().duration_ms, Some(3_500));
    }

    #[test]
    fn turns_and_steps_follow_the_common_git_dir_and_a_step_can_be_updated() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let linked = sb.path("linked");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        let store = Store::open(&sb.state, &linked).unwrap();
        let main = Store::open(&sb.state, &repo).unwrap();
        assert!(main.steps().unwrap().is_empty());
        let metrics = Metrics {
            model: Some("actual-model".into()),
            tokens: Some((100, 10)),
            duration_ms: 1500,
            limit_share: vec![LimitShare {
                window: "Week".into(),
                percent: 1.5,
                resets_at_ms: 42,
            }],
        };
        let turn = TurnRecord {
            id: "turn-1".into(),
            session: "session-1".into(),
            provider: "claude".into(),
            finished_at_ms: 4,
            metrics: metrics.clone(),
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: Some(0.01),
            scope: None,
            effort: None,
        };
        store.save_turn(&turn).unwrap();
        let mut step = StepRecord {
            id: "plan-1-step-1".into(),
            finished_at_ms: 8,
            metrics,
            gate: None,
            step: None,
        };
        store.save_step(&step).unwrap();
        step.gate = Some(GateResult::Failed);
        store.save_step(&step).unwrap();
        assert_eq!(main.turns().unwrap(), [turn]);
        assert_eq!(main.steps().unwrap(), [step.clone()]);
        step.id = "../outside".into();
        assert!(store.save_step(&step).is_err());
        assert!(!linked.join(".detached").exists());
    }
}
