use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::backend::{Limit, StopReason};
use crate::error::{Error, Result};
use crate::sessions::plan_loop::{Plan, StepReport};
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
                let start = before.iter().find(|l| {
                    l.name == end.name && l.resets == Some(resets_at_ms) && l.read_at <= end.read_at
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
            Self::Step => "Plan step",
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

impl PlanStep {
    pub fn record_id(plan: &str, index: usize) -> String {
        format!("{plan}-{index}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateResult {
    Passed,
    Failed,
}

pub struct Store {
    runs: PathBuf,
    loops: Option<PathBuf>,
}

impl Store {
    pub fn open_global(core: &AppState) -> Result<Self> {
        Ok(Self {
            runs: store::real_root(&core.data_dir)?.join("runs"),
            loops: None,
        })
    }

    fn from_repo(repo: RepoStore) -> Self {
        Self {
            runs: repo.local.join("runs"),
            loops: Some(repo.local.join("loop")),
        }
    }

    pub fn open(core: &AppState, cwd: &Path) -> Result<Self> {
        if cwd.as_os_str().is_empty() {
            return Self::open_global(core);
        }
        match RepoStore::open(core, cwd) {
            Ok(repo) => Ok(Self::from_repo(repo)),
            Err(Error::Git { .. }) => Self::open_global(core),
            Err(Error::Io(e)) if e.kind() == ErrorKind::NotFound => Self::open_global(core),
            Err(e) => Err(e),
        }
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

    pub fn plan_store(&self) -> Option<&Path> {
        self.loops.as_deref()
    }

    pub fn save_plan(&self, id: &str, checkpoint: &impl Serialize) -> Result<()> {
        let path = self.plan_path(id, "active.json")?;
        fs::create_dir_all(path.parent().unwrap())?;
        let _ = fs::remove_file(self.plan_path(id, "ended")?);
        store::atomic(&path, &serde_json::to_vec(checkpoint)?)
    }

    pub fn finish_plan(&self, id: &str) -> Result<()> {
        let active = self.plan_path(id, "active.json")?;
        match fs::remove_file(&active) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        if active.parent().is_some_and(Path::is_dir) {
            store::atomic(&self.plan_path(id, "ended")?, b"")?;
        }
        Ok(())
    }

    /// Records a `refs/detached/loop/` backup prefix owned by plan `id`.
    pub fn record_plan_ref(&self, id: &str, prefix: &str) -> Result<()> {
        let path = self.plan_path(id, "refs")?;
        let mut lines = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        if !lines.lines().any(|l| l == prefix) {
            if !lines.is_empty() && !lines.ends_with('\n') {
                lines.push('\n');
            }
            lines.push_str(prefix);
            lines.push('\n');
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            store::atomic(&path, lines.as_bytes())?;
        }
        Ok(())
    }

    /// Deletes every turn record belonging to `session`.
    pub fn delete_session_turns(&self, session: &str) -> Result<usize> {
        #[derive(Deserialize)]
        struct SessionOnly {
            session: String,
        }
        let dir = self.runs.join("turns");
        store::no_links(&dir)?;
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e.into()),
        };
        let mut deleted = 0;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") || !entry.file_type()?.is_file() {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Ok(rec) = serde_json::from_slice::<SessionOnly>(&bytes) else {
                continue;
            };
            if rec.session == session {
                match fs::remove_file(&path) {
                    Ok(()) => deleted += 1,
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        Ok(deleted)
    }

    pub fn active_plans<T: DeserializeOwned>(&self) -> Result<Vec<Result<(String, T)>>> {
        let Some(dir) = &self.loops else {
            return Ok(vec![]);
        };
        store::no_links(dir)?;
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
            Err(e) => return Err(e.into()),
        };
        let mut active = vec![];
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let record = self
                .plan_path(&id, "active.json")
                .and_then(|path| match fs::read(path) {
                    Ok(bytes) => Ok(Some((id, serde_json::from_slice(&bytes)?))),
                    Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                    Err(e) => Err(e.into()),
                });
            active.extend(record.transpose());
        }
        Ok(active)
    }

    pub fn write_plan_state(&self, id: &str, plan: &Plan, start: &str) -> Result<String> {
        let path = self.plan_path(id, "STATE")?;

        let mut head = start.to_owned();
        let mut completed = 0;
        let mut progress = String::new();
        let mut usage = Metrics::default();
        for (offset, step) in plan.steps.iter().enumerate() {
            let index = offset + 1;
            let record = self.record_path("steps", &PlanStep::record_id(id, index))?;
            let record: StepRecord = match fs::read(record) {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    let item = step.item.trim().lines().next().unwrap_or_default();
                    let _ = writeln!(progress, "Next step {index} — {item}");
                    break;
                }
                Err(e) => return Err(e.into()),
            };
            let details = record
                .step
                .filter(|s| s.plan == id && s.index == index)
                .ok_or_else(|| {
                    Error::Other(format!("Invalid record for plan {id} step {index}."))
                })?;
            usage.add_turn(&record.metrics);
            let item = details.item.trim().lines().next().unwrap_or_default();
            let attempts = details.attempts;
            if let (Some(GateResult::Passed), Some(report), None) =
                (record.gate, details.report, &details.failure)
            {
                head = report.sha;
                completed += 1;
                let _ = writeln!(
                    progress,
                    "Step {index} passed at {head} (attempt {attempts}) — {item}"
                );
            } else {
                let reason = details
                    .failure
                    .as_deref()
                    .and_then(|text| text.lines().next())
                    .unwrap_or("Awaiting verification");
                let _ = writeln!(
                    progress,
                    "Step {index} (attempt {attempts}) — {item}\n{reason}"
                );
                break;
            }
        }
        let total = plan.steps.len();
        let mut state = format!(
            "Plan {id}\nStage branch {}\nVerified HEAD {head}\nCompleted {completed} of {total} steps\n\n{progress}",
            plan.branch,
        );
        if let Some(budget) = plan.budget {
            let _ = writeln!(
                state,
                "\nToken budget — {} of {budget} reported tokens used",
                usage.total_tokens()
            );
        }
        if !usage.limit_share.is_empty() {
            state.push_str("\nObserved limit share\n");
            for share in usage.limit_share {
                let _ = writeln!(
                    state,
                    "{} — {:.2}% (reset at {} ms)",
                    share.window, share.percent, share.resets_at_ms
                );
            }
        }
        fs::create_dir_all(path.parent().unwrap())?;
        store::atomic(&path, state.as_bytes())?;
        Ok(state)
    }

    fn plan_path(&self, id: &str, file: &str) -> Result<PathBuf> {
        check_id(id)?;
        let path = self
            .loops
            .as_ref()
            .ok_or_else(|| Error::Other("Plan progress requires a repository store.".into()))?
            .join(id)
            .join(file);
        store::no_links(&path)?;
        Ok(path)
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

/// Deletes every turn record for `session` across `repos` and the global store.
pub fn delete_chat_turns(core: &AppState, session: &str, repos: &[&Path]) -> Result<usize> {
    let mut seen = BTreeSet::new();
    let mut deleted = 0;
    let mut first_err = None;
    let mut sweep = |store: Store| {
        if seen.insert(store.runs.clone()) {
            match store.delete_session_turns(session) {
                Ok(n) => deleted += n,
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
        }
    };
    let mut unresolved = false;
    for repo in repos {
        if repo.as_os_str().is_empty() {
            continue;
        }
        match RepoStore::open(core, repo) {
            Ok(repo) => sweep(Store::from_repo(repo)),
            Err(_) => unresolved = true,
        }
    }
    if unresolved {
        for repo in core.all_repos() {
            if let Ok(repo) = RepoStore::open(core, Path::new(&repo.path)) {
                sweep(Store::from_repo(repo));
            }
        }
    }
    if let Ok(global) = Store::open_global(core) {
        sweep(global);
    }
    if let Some(err) = first_err {
        return Err(err);
    }
    Ok(deleted)
}

fn check_id(id: &str) -> Result<()> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(Error::Other("Invalid run record id".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::sessions::plan_loop::Step;

    #[test]
    fn plan_state_projects_saved_attempts_into_the_common_git_dir() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let linked = sb.path("linked");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "stage", linked.to_str().unwrap()],
        );
        let plan = Plan {
            agent: Default::default(),
            repo: linked.display().to_string(),
            branch: "stage".into(),
            request_id: None,
            budget: Some(500),
            plugins: None,
            steps: ["First change", "Second change"]
                .map(|item| Step {
                    item: item.into(),
                    check: "Check the change".into(),
                    paths: vec![],
                })
                .into(),
        };
        let store = Store::open(&sb.state, &linked).unwrap();
        let main = Store::open(&sb.state, &repo).unwrap();
        let start = sb.git(&linked, &["rev-parse", "HEAD"]);
        let path = repo.join(".git/detached/loop/plan/STATE");
        let initial = store.write_plan_state("plan", &plan, &start).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), initial);
        assert!(initial.contains("Completed 0 of 2 steps"));
        assert!(initial.contains("Token budget — 0 of 500 reported tokens used"));
        assert!(initial.contains("Next step 1 — First change"));

        let mut record = StepRecord {
            id: PlanStep::record_id("plan", 1),
            finished_at_ms: 1,
            metrics: Metrics {
                tokens: Some((100, 10)),
                limit_share: vec![LimitShare {
                    window: "5h".into(),
                    percent: 1.5,
                    resets_at_ms: 42,
                }],
                ..Metrics::default()
            },
            gate: Some(GateResult::Failed),
            step: Some(PlanStep {
                plan: "plan".into(),
                index: 1,
                item: "First change".into(),
                branch: plan.branch.clone(),
                base_sha: start.clone(),
                worker: None,
                attempts: 1,
                report: Some(StepReport {
                    sha: "1".repeat(40),
                    summary: "Changed the code".into(),
                }),
                failure: Some("The check failed.\nFull output".into()),
                log_id: None,
            }),
        };
        store.save_step(&record).unwrap();
        let failed = main.write_plan_state("plan", &plan, &start).unwrap();
        assert!(failed.contains(&format!("Verified HEAD {start}")));
        assert!(failed.contains("Completed 0 of 2 steps"));
        assert!(failed.contains("Token budget — 110 of 500 reported tokens used"));
        assert!(failed.contains("Step 1 (attempt 1) — First change\nThe check failed."));
        assert!(!failed.contains(&"1".repeat(40)));
        assert!(!failed.contains("Full output"));
        assert_eq!(
            store
                .write_plan_state("another-plan", &plan, &start)
                .unwrap(),
            initial.replacen("Plan plan", "Plan another-plan", 1)
        );

        let step = record.step.as_mut().unwrap();
        step.failure = None;
        step.attempts = 2;
        let sha = "2".repeat(40);
        step.report.as_mut().unwrap().sha = sha.clone();
        record.gate = Some(GateResult::Passed);
        record.metrics.limit_share[0].percent = 2.5;
        store.save_step(&record).unwrap();
        let passed = main.write_plan_state("plan", &plan, &start).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), passed);
        assert!(passed.contains(&format!("Verified HEAD {sha}")));
        assert!(passed.contains("Completed 1 of 2 steps"));
        assert!(passed.contains("Next step 2 — Second change"));
        assert!(passed.contains("5h — 2.50%"));
        assert!(!passed.contains("The check failed"));
        fs::remove_file(&path).unwrap();
        assert_eq!(
            main.write_plan_state("plan", &plan, &start).unwrap(),
            passed
        );
        assert!(store.write_plan_state("../escape", &plan, &start).is_err());
        store.save_plan("plan", &plan).unwrap();
        let active = main.active_plans::<Plan>().unwrap().pop().unwrap().unwrap();
        assert_eq!(active, ("plan".into(), plan));
        main.finish_plan("plan").unwrap();
        assert!(store.active_plans::<Plan>().unwrap().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), passed);
        assert_eq!(sb.git(&linked, &["status", "--porcelain"]), "");
    }

    #[test]
    fn shares_require_both_samples_in_the_same_window() {
        let limit = |name: &str, used, resets| Limit {
            name: name.into(),
            used,
            resets,
            read_at: 0,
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
            kind: TurnKind::Worker,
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
            cost_per_turn: true,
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
            cache_read: None,
            cache_write: None,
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
            kind: TurnKind::Chat,
            finished_at_ms: 4,
            metrics: metrics.clone(),
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: Some(0.01),
            cost_per_turn: true,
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

    fn chat_turn(id: &str, session: &str) -> TurnRecord {
        TurnRecord {
            id: id.into(),
            session: session.into(),
            provider: "claude".into(),
            kind: TurnKind::Chat,
            finished_at_ms: 1,
            metrics: Metrics::default(),
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: None,
            cost_per_turn: true,
            scope: None,
            effort: None,
        }
    }

    #[test]
    fn delete_chat_turns_removes_only_matching_session() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let repo_store = Store::open(&sb.state, &repo).unwrap();
        let global_store = Store::open_global(&sb.state).unwrap();
        repo_store.save_turn(&chat_turn("r1", "chat-a")).unwrap();
        repo_store.save_turn(&chat_turn("r2", "chat-b")).unwrap();
        global_store.save_turn(&chat_turn("g1", "chat-a")).unwrap();
        global_store.save_turn(&chat_turn("g2", "chat-b")).unwrap();

        let removed = delete_chat_turns(&sb.state, "chat-a", &[repo.as_path()]).unwrap();
        assert_eq!(removed, 2);
        assert_eq!(
            repo_store
                .turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["r2"]
        );
        assert_eq!(
            global_store
                .turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["g2"]
        );
    }

    #[test]
    fn delete_chat_turns_finds_turns_after_linked_worktree_is_removed() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("repo");
        let folder = repo.parent().unwrap().display().to_string();
        sb.state.add_folder(None, folder).unwrap();
        let linked = sb.path("linked");
        sb.git(
            &repo,
            &["worktree", "add", "-qb", "linked", linked.to_str().unwrap()],
        );
        let linked_store = Store::open(&sb.state, &linked).unwrap();
        linked_store.save_turn(&chat_turn("w1", "chat-a")).unwrap();
        linked_store.save_turn(&chat_turn("w2", "chat-b")).unwrap();
        sb.git(
            &repo,
            &["worktree", "remove", "--force", linked.to_str().unwrap()],
        );
        assert!(!linked.exists());

        let removed = delete_chat_turns(&sb.state, "chat-a", &[linked.as_path()]).unwrap();
        assert_eq!(removed, 1);
        let main = Store::open(&sb.state, &repo).unwrap();
        assert_eq!(
            main.turns()
                .unwrap()
                .iter()
                .map(|t| t.id.as_str())
                .collect::<Vec<_>>(),
            ["w2"]
        );
    }
}
