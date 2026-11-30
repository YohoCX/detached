use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::backend::{Limit, StopReason};
use crate::error::{Error, Result};
use crate::state::AppState;
use crate::store::{self, RepoStore};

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
        };
        store.save_turn(&turn).unwrap();
        let mut step = StepRecord {
            id: "plan-1-step-1".into(),
            finished_at_ms: 8,
            metrics,
            gate: None,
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
