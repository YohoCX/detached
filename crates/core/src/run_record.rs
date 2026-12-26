mod retention;
pub(crate) mod summary;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::backend::{Limit, StopReason};
use crate::error::{Error, Result};
use crate::state::AppState;
use crate::store::{self, RepoStore};

pub use retention::delete_chat_turns;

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
            .filter(|end| !end.disabled)
            .filter_map(|end| {
                let resets_at_ms = end.resets?;
                let start = before.iter().find(|l| {
                    !l.disabled
                        && l.name == end.name
                        && l.resets == Some(resets_at_ms)
                        && l.read_at <= end.read_at
                })?;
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write: Option<u64>,
    pub duration_ms: u64,
    pub limit_share: Vec<LimitShare>,
}

impl Metrics {
    pub fn total_tokens(&self) -> u64 {
        self.tokens
            .map_or(0, |(i, o)| i.saturating_add(o))
            .saturating_add(self.cache_read.unwrap_or(0))
            .saturating_add(self.cache_write.unwrap_or(0))
    }

    pub fn add_limit_share(&mut self, share: LimitShare) {
        if let Some(total) = self
            .limit_share
            .iter_mut()
            .find(|s| s.window == share.window && s.resets_at_ms == share.resets_at_ms)
        {
            total.percent += share.percent;
        } else {
            self.limit_share.push(share);
        }
    }

    pub fn add_turn(&mut self, turn: &Self) {
        if turn.model.is_some() {
            self.model.clone_from(&turn.model);
        }
        if let Some((i, o)) = turn.tokens {
            let (input, output) = self.tokens.unwrap_or_default();
            self.tokens = Some((input.saturating_add(i), output.saturating_add(o)));
        }
        if let Some(c) = turn.cache_read {
            self.cache_read = Some(self.cache_read.unwrap_or(0).saturating_add(c));
        }
        if let Some(c) = turn.cache_write {
            self.cache_write = Some(self.cache_write.unwrap_or(0).saturating_add(c));
        }
        self.duration_ms = self.duration_ms.saturating_add(turn.duration_ms);
        for share in &turn.limit_share {
            self.add_limit_share(share.clone());
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TurnKind {
    #[default]
    Chat,
    Mission,
    Worker,
    Step,
    Council,
    Draft,
}

impl TurnKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Mission => "mission",
            Self::Worker => "worker",
            Self::Step => "step",
            Self::Council => "council",
            Self::Draft => "draft",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Mission => "Mission",
            Self::Worker => "Worker",
            Self::Step => "Task",
            Self::Council => "Council",
            Self::Draft => "Draft",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnRecord {
    pub id: String,
    pub session: String,
    pub provider: String,
    #[serde(default)]
    pub kind: TurnKind,
    pub finished_at_ms: i64,
    pub metrics: Metrics,
    pub outcome: TurnOutcome,
    pub cost: Option<f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cost_per_turn: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The mission it belongs to, as its chat may lose its home later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    Stopped(StopReason),
    Failed,
    Interrupted,
}

pub struct Store {
    runs: PathBuf,
    usage: Option<summary::Mirror>,
}

impl Store {
    pub fn open_global(core: &AppState) -> Result<Self> {
        Ok(Self {
            runs: store::real_root(&core.data_dir)?.join("runs"),
            usage: None,
        })
    }

    fn from_repo(core: &AppState, repo: RepoStore) -> Result<Self> {
        let usage = Some(summary::Mirror::for_repo(core, &repo)?);
        Ok(Self {
            runs: repo.local.join("runs"),
            usage,
        })
    }

    pub fn open(core: &AppState, cwd: &Path) -> Result<Self> {
        if cwd.as_os_str().is_empty() {
            return Self::open_global(core);
        }
        match RepoStore::open(core, cwd) {
            Ok(repo) => Self::from_repo(core, repo),
            Err(Error::Git { .. }) => Self::open_global(core),
            Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => Self::open_global(core),
            Err(e) => Err(e),
        }
    }

    pub fn save_turn(&self, turn: &TurnRecord) -> Result<()> {
        self.save("turns", &turn.id, turn)?;
        if let Some(usage) = &self.usage {
            usage.save(turn)?;
        }
        Ok(())
    }

    pub fn turns(&self) -> Result<Vec<TurnRecord>> {
        let mut records: Vec<TurnRecord> = self.read("turns")?;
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
        let path = self.record_path(kind, id)?;
        fs::create_dir_all(path.parent().unwrap())?;
        store::atomic(&path, &serde_json::to_vec(record)?)
    }

    fn record_path(&self, kind: &str, id: &str) -> Result<PathBuf> {
        check_id(id)?;
        let path = self.runs.join(kind).join(format!("run-{id}.json"));
        store::no_links(&path)?;
        Ok(path)
    }

    fn read<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let dir = self.runs.join(kind);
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

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(Error::Other("Invalid run record id".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
