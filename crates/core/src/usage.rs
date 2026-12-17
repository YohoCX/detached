//! Token, cost, duration and limit-share aggregation over saved turn records.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use chrono::{DateTime, NaiveDate};
use serde::{Deserialize, Serialize};

use crate::adapters::PROVIDERS;
use crate::chat_index;
use crate::error::{Error, Result};
use crate::run_record::{Metrics, TurnKind, TurnRecord};
use crate::state::AppState;
use crate::store::{self, RepoStore};

/// Settings block for per-model token prices.
pub const BLOCK: &str = "usage";

const DAY_MS: i64 = 86_400_000;

/// USD per million tokens, set by the user in Settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pricing {
    /// Model id -> USD per million tokens. Empty by default; never invent prices.
    pub models: BTreeMap<String, ModelPrice>,
}

impl Pricing {
    pub fn estimate(&self, metrics: &Metrics) -> Option<f64> {
        let model = metrics.model.as_deref()?;
        let price = self.models.get(model)?;
        if metrics.tokens.is_none() && metrics.cache_read.is_none() && metrics.cache_write.is_none()
        {
            return None;
        }
        let (input, output) = metrics.tokens.unwrap_or_default();
        let cache_read = metrics.cache_read.unwrap_or(0);
        let cache_write = metrics.cache_write.unwrap_or(0);
        let cost = (input as f64 * price.input
            + output as f64 * price.output
            + cache_read as f64 * price.cache_read
            + cache_write as f64 * price.cache_write)
            / 1_000_000.0;
        (cost.is_finite() && cost >= 0.0).then_some(cost)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Period {
    Today,
    Days7,
    Days30,
    All,
    Custom { start_ms: i64, end_ms: i64 },
}

impl Period {
    pub fn bounds(self, now_ms: i64) -> Option<(i64, i64)> {
        let today = day_start_ms(now_ms);
        match self {
            Self::Today => Some((today, today + DAY_MS - 1)),
            Self::Days7 => Some((today - 6 * DAY_MS, today + DAY_MS - 1)),
            Self::Days30 => Some((today - 29 * DAY_MS, today + DAY_MS - 1)),
            Self::All => None,
            Self::Custom { start_ms, end_ms } => Some((start_ms.min(end_ms), start_ms.max(end_ms))),
        }
    }

    pub fn from_dates(start: &str, end: &str) -> Result<Self> {
        let parse = |s: &str| {
            NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
                .map_err(|_| Error::Other(format!("Invalid date '{s}' (expected YYYY-MM-DD).")))
        };
        let (d1, d2) = (parse(start)?, parse(end)?);
        let (first, last) = (d1.min(d2), d1.max(d2));
        let start_ms = first
            .and_hms_opt(0, 0, 0)
            .ok_or_else(|| Error::Other("Invalid start date.".into()))?
            .and_utc()
            .timestamp_millis();
        let end_ms = last
            .and_hms_opt(23, 59, 59)
            .ok_or_else(|| Error::Other("Invalid end date.".into()))?
            .and_utc()
            .timestamp_millis()
            + 999;
        Ok(Self::Custom { start_ms, end_ms })
    }

    pub fn slug(self) -> String {
        match self {
            Self::Today => "today".into(),
            Self::Days7 => "7d".into(),
            Self::Days30 => "30d".into(),
            Self::All => "all".into(),
            Self::Custom { start_ms, end_ms } => {
                format!("{}-to-{}", day_key(start_ms), day_key(end_ms))
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupBy {
    Provider,
    Model,
    Repo,
    Kind,
    Session,
    Day,
}

impl GroupBy {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Model => "model",
            Self::Repo => "repo",
            Self::Kind => "kind",
            Self::Session => "session",
            Self::Day => "day",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub duration_ms: u64,
    pub reported_cost: Option<f64>,
    pub estimated_cost: Option<f64>,
    pub limit_share: BTreeMap<String, f64>,
}

impl Totals {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    fn add(&mut self, record: &TurnRecord, estimated: Option<f64>) {
        self.turns = self.turns.saturating_add(1);
        if let Some((i, o)) = record.metrics.tokens {
            self.input_tokens = self.input_tokens.saturating_add(i);
            self.output_tokens = self.output_tokens.saturating_add(o);
        }
        if let Some(c) = record.metrics.cache_read {
            self.cache_read_tokens = self.cache_read_tokens.saturating_add(c);
        }
        if let Some(c) = record.metrics.cache_write {
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(c);
        }
        self.duration_ms = self.duration_ms.saturating_add(record.metrics.duration_ms);
        if let Some(c) = record.cost.filter(|c| c.is_finite() && *c >= 0.0) {
            self.reported_cost = Some(self.reported_cost.unwrap_or(0.0) + c);
        }
        if let Some(c) = estimated.filter(|c| c.is_finite() && *c >= 0.0) {
            self.estimated_cost = Some(self.estimated_cost.unwrap_or(0.0) + c);
        }
        for share in &record.metrics.limit_share {
            if share.percent.is_finite() && share.percent >= 0.0 {
                *self.limit_share.entry(share.window.clone()).or_default() += share.percent;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub label: String,
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionRow {
    pub id: String,
    pub title: String,
    pub provider: String,
    pub repo: Option<String>,
    pub cwd: Option<String>,
    pub last_at_ms: i64,
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DayRow {
    pub day: String,
    pub by_provider: BTreeMap<String, Totals>,
    pub totals: Totals,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub totals: Totals,
    pub by_provider: Vec<Row>,
    pub by_model: Vec<Row>,
    pub by_repo: Vec<Row>,
    pub by_kind: Vec<Row>,
    pub by_session: Vec<SessionRow>,
    pub by_day: Vec<DayRow>,
}

impl Report {
    pub fn csv(&self, group: GroupBy) -> String {
        let mut out = String::from(
            "group,key,label,turns,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,total_tokens,duration_ms,reported_cost_usd,estimated_cost_usd\n",
        );
        let name = group.as_str();
        let mut push = |key: &str, label: &str, t: &Totals| {
            let reported = t
                .reported_cost
                .map_or_else(String::new, |c| format!("{c:.6}"));
            let estimated = t
                .estimated_cost
                .map_or_else(String::new, |c| format!("{c:.6}"));
            let _ = writeln!(
                out,
                "{},{},{},{},{},{},{},{},{},{},{},{}",
                csv_cell(name),
                csv_cell(key),
                csv_cell(label),
                t.turns,
                t.input_tokens,
                t.output_tokens,
                t.cache_read_tokens,
                t.cache_write_tokens,
                t.total_tokens(),
                t.duration_ms,
                reported,
                estimated,
            );
        };
        match group {
            GroupBy::Provider => {
                for r in &self.by_provider {
                    push(&r.key, &r.label, &r.totals);
                }
            }
            GroupBy::Model => {
                for r in &self.by_model {
                    push(&r.key, &r.label, &r.totals);
                }
            }
            GroupBy::Repo => {
                for r in &self.by_repo {
                    push(&r.key, &r.label, &r.totals);
                }
            }
            GroupBy::Kind => {
                for r in &self.by_kind {
                    push(&r.key, &r.label, &r.totals);
                }
            }
            GroupBy::Session => {
                for r in &self.by_session {
                    push(&r.id, &r.title, &r.totals);
                }
            }
            GroupBy::Day => {
                for r in &self.by_day {
                    push(&r.day, &r.day, &r.totals);
                }
            }
        }
        out
    }
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

struct CachedTurn {
    mtime: SystemTime,
    len: u64,
    record: TurnRecord,
}

#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<PathBuf, CachedTurn>>,
}

impl Cache {
    fn read_dir(&self, dir: &Path, out: &mut Vec<TurnRecord>) -> Result<()> {
        if store::no_links(dir).is_err() {
            return Ok(());
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let mut cache = self.entries.lock().unwrap();
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let Ok(mtime) = meta.modified() else { continue };
            let len = meta.len();
            if let Some(hit) = cache.get(&path)
                && hit.mtime == mtime
                && hit.len == len
            {
                out.push(hit.record.clone());
                continue;
            }
            let Ok(bytes) = fs::read(&path) else { continue };
            let Ok(record) = serde_json::from_slice::<TurnRecord>(&bytes) else {
                continue;
            };
            out.push(record.clone());
            cache.insert(path, CachedTurn { mtime, len, record });
        }
        Ok(())
    }
}

struct Source {
    turns_dir: PathBuf,
    repo_key: String,
    repo_label: String,
}

fn sources(core: &AppState) -> Result<Vec<Source>> {
    let mut out = Vec::new();
    let mut seen_dirs = HashSet::new();
    let global = store::real_root(&core.data_dir)?.join("runs").join("turns");
    if seen_dirs.insert(global.clone()) {
        out.push(Source {
            turns_dir: global,
            repo_key: String::new(),
            repo_label: "Global".into(),
        });
    }
    let mut seen_mains = HashSet::new();
    let mut repos = core.all_repos();
    // Main repos before linked worktrees so deduplication keeps the main repo's path and name.
    repos.sort_by_key(|r| r.worktree_of.is_some());
    for repo in repos {
        if repo
            .worktree_of
            .as_deref()
            .is_some_and(|m| seen_mains.contains(Path::new(m)))
        {
            continue;
        }
        let Ok(rs) = RepoStore::open(core, Path::new(&repo.path)) else {
            continue;
        };
        let main = repo.worktree_of.as_deref().unwrap_or(&repo.path);
        seen_mains.insert(PathBuf::from(main));
        let turns_dir = rs.local.join("runs").join("turns");
        if seen_dirs.insert(turns_dir.clone()) {
            out.push(Source {
                turns_dir,
                repo_key: repo.path,
                repo_label: repo.name,
            });
        }
    }
    Ok(out)
}

pub fn provider_label(id: &str) -> String {
    PROVIDERS
        .iter()
        .find(|p| p.id == id)
        .map_or_else(|| id.to_owned(), |p| p.name.to_owned())
}

pub fn report(core: &AppState, period: Period) -> Result<Report> {
    report_at(core, period, crate::os::now_ms() as i64)
}

pub fn report_at(core: &AppState, period: Period, now_ms: i64) -> Result<Report> {
    let pricing = core.usage_pricing();
    let bounds = period.bounds(now_ms);
    let index = chat_index::index(core);
    let mut report = Report::default();
    let mut providers = BTreeMap::<String, Totals>::new();
    let mut models = BTreeMap::<String, Totals>::new();
    let mut repos = BTreeMap::<String, (String, Totals)>::new();
    let mut kinds = BTreeMap::<TurnKind, Totals>::new();
    let mut sessions = HashMap::<String, SessionRow>::new();
    let mut days = BTreeMap::<String, DayRow>::new();
    let mut seen_turns = HashSet::<String>::new();

    for src in sources(core)? {
        let mut records = Vec::new();
        core.usage.read_dir(&src.turns_dir, &mut records)?;
        for rec in records {
            if let Some((start, end)) = bounds
                && (rec.finished_at_ms < start || rec.finished_at_ms > end)
            {
                continue;
            }
            if !seen_turns.insert(rec.id.clone()) {
                continue;
            }
            let est = pricing.estimate(&rec.metrics);
            report.totals.add(&rec, est);
            providers
                .entry(rec.provider.clone())
                .or_default()
                .add(&rec, est);
            let model_key = rec.metrics.model.clone().unwrap_or_default();
            models.entry(model_key).or_default().add(&rec, est);
            repos
                .entry(src.repo_key.clone())
                .or_insert_with(|| (src.repo_label.clone(), Totals::default()))
                .1
                .add(&rec, est);
            kinds.entry(rec.kind).or_default().add(&rec, est);

            let day = day_key(rec.finished_at_ms);
            let day_row = days.entry(day.clone()).or_insert_with(|| DayRow {
                day,
                by_provider: BTreeMap::new(),
                totals: Totals::default(),
            });
            day_row.totals.add(&rec, est);
            day_row
                .by_provider
                .entry(rec.provider.clone())
                .or_default()
                .add(&rec, est);

            let entry = sessions.entry(rec.session.clone()).or_insert_with(|| {
                let meta = index.get(&rec.session);
                let title = meta
                    .and_then(|e| {
                        e.title
                            .as_deref()
                            .or_else(|| e.home.as_ref().and_then(|h| h.title.as_deref()))
                    })
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| short_id(&rec.session));
                let cwd = meta
                    .and_then(|e| e.cwd.clone())
                    .or_else(|| (!src.repo_key.is_empty()).then(|| src.repo_key.clone()));
                SessionRow {
                    id: rec.session.clone(),
                    title,
                    provider: rec.provider.clone(),
                    repo: (!src.repo_key.is_empty()).then(|| src.repo_label.clone()),
                    cwd,
                    last_at_ms: rec.finished_at_ms,
                    totals: Totals::default(),
                }
            });
            entry.last_at_ms = entry.last_at_ms.max(rec.finished_at_ms);
            entry.totals.add(&rec, est);
        }
    }

    report.by_provider = providers
        .into_iter()
        .map(|(key, totals)| Row {
            label: provider_label(&key),
            key,
            totals,
        })
        .collect();
    report
        .by_provider
        .sort_by_key(|a| std::cmp::Reverse(a.totals.total_tokens()));

    report.by_model = models
        .into_iter()
        .map(|(key, totals)| Row {
            label: if key.is_empty() {
                "Unknown".into()
            } else {
                key.clone()
            },
            key,
            totals,
        })
        .collect();
    report
        .by_model
        .sort_by_key(|a| std::cmp::Reverse(a.totals.total_tokens()));

    report.by_repo = repos
        .into_iter()
        .map(|(key, (label, totals))| Row { key, label, totals })
        .collect();
    report
        .by_repo
        .sort_by_key(|a| std::cmp::Reverse(a.totals.total_tokens()));

    report.by_kind = kinds
        .into_iter()
        .map(|(kind, totals)| Row {
            key: kind.as_str().into(),
            label: kind.label().into(),
            totals,
        })
        .collect();
    report
        .by_kind
        .sort_by_key(|a| std::cmp::Reverse(a.totals.total_tokens()));

    report.by_session = sessions.into_values().collect();
    report.by_session.sort_by(|a, b| {
        b.totals
            .total_tokens()
            .cmp(&a.totals.total_tokens())
            .then_with(|| b.last_at_ms.cmp(&a.last_at_ms))
    });

    report.by_day = days.into_values().collect();
    Ok(report)
}

fn day_start_ms(ms: i64) -> i64 {
    ms.div_euclid(DAY_MS) * DAY_MS
}

pub fn today_iso() -> String {
    day_key(crate::os::now_ms() as i64)
}

fn day_key(ms: i64) -> String {
    DateTime::from_timestamp_millis(ms)
        .map_or_else(|| "1970-01-01".into(), |d| d.format("%Y-%m-%d").to_string())
}

fn short_id(id: &str) -> String {
    let short: String = id.chars().take(12).collect();
    if short.len() < id.len() {
        format!("{short}…")
    } else {
        short
    }
}

impl AppState {
    pub fn usage_pricing(&self) -> Pricing {
        self.get_settings().block(BLOCK).unwrap_or_default()
    }

    pub fn set_usage_pricing(&self, pricing: Pricing) -> Result<()> {
        self.set_block(BLOCK, pricing).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::StopReason;
    use crate::git::testutil::Sandbox;
    use crate::run_record::{LimitShare, Store, TurnOutcome};

    fn turn(
        id: &str,
        provider: &str,
        kind: TurnKind,
        model: Option<&str>,
        finished_at_ms: i64,
        tokens: Option<(u64, u64)>,
        cost: Option<f64>,
    ) -> TurnRecord {
        TurnRecord {
            id: id.into(),
            session: format!("sess-{id}"),
            provider: provider.into(),
            kind,
            finished_at_ms,
            metrics: Metrics {
                model: model.map(String::from),
                tokens,
                cache_read: None,
                cache_write: None,
                duration_ms: 1_500,
                limit_share: vec![LimitShare {
                    window: "5h".into(),
                    percent: 2.0,
                    resets_at_ms: 9_999,
                }],
            },
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost,
            scope: None,
            effort: None,
        }
    }

    #[test]
    fn aggregates_periods_and_breakdowns_with_session_titles_and_csv() {
        let sb = Sandbox::new();
        let ws = sb.path("ws");
        let repo = ws.join("alpha");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "hi\n", "init");
        sb.state.add_folder(None, ws.display().to_string()).unwrap();
        chat_index::retitle(&sb.state, "sess-t1", "Refactor auth").unwrap();

        let now = 1_765_000_000_000i64; // 2025-12-06 UTC
        let today = day_start_ms(now) + 3_600_000;
        let five_days_ago = today - 5 * DAY_MS;
        let twenty_days_ago = today - 20 * DAY_MS;
        let old = today - 45 * DAY_MS;

        let store = Store::open(&sb.state, &repo).unwrap();
        let mut t1 = turn(
            "t1",
            "claude",
            TurnKind::Mission,
            Some("claude-sonnet-4"),
            today,
            Some((1_000, 500)),
            Some(0.05),
        );
        t1.metrics.cache_read = Some(200);
        t1.metrics.cache_write = Some(100);
        store.save_turn(&t1).unwrap();
        let mut t2 = turn(
            "t2",
            "codex",
            TurnKind::Worker,
            Some("gpt-5"),
            five_days_ago,
            Some((2_000, 400)),
            None,
        );
        t2.metrics.cache_read = Some(600);
        store.save_turn(&t2).unwrap();
        store
            .save_turn(&turn(
                "t3",
                "claude",
                TurnKind::Council,
                Some("claude-sonnet-4"),
                twenty_days_ago,
                Some((500, 100)),
                Some(0.01),
            ))
            .unwrap();
        store
            .save_turn(&turn(
                "t4",
                "claude",
                TurnKind::Step,
                Some("claude-sonnet-4"),
                old,
                Some((9_000, 1_000)),
                Some(0.20),
            ))
            .unwrap();

        let r_today = report_at(&sb.state, Period::Today, now).unwrap();
        assert_eq!(r_today.totals.turns, 1);
        assert_eq!(r_today.totals.input_tokens, 1_000);
        assert_eq!(r_today.totals.output_tokens, 500);
        assert_eq!(r_today.totals.cache_read_tokens, 200);
        assert_eq!(r_today.totals.cache_write_tokens, 100);
        assert_eq!(r_today.totals.total_tokens(), 1_800);
        assert_eq!(r_today.by_session[0].title, "Refactor auth");

        let r_7d = report_at(&sb.state, Period::Days7, now).unwrap();
        assert_eq!(r_7d.totals.turns, 2);
        assert_eq!(r_7d.by_provider.len(), 2);
        assert_eq!(r_7d.by_day.len(), 2);
        assert_eq!(r_7d.totals.limit_share.get("5h"), Some(&4.0));

        let r_30d = report_at(&sb.state, Period::Days30, now).unwrap();
        assert_eq!(r_30d.totals.turns, 3);

        let r_all = report_at(&sb.state, Period::All, now).unwrap();
        assert_eq!(r_all.totals.turns, 4);
        assert_eq!(r_all.by_kind.len(), 4);

        let custom = Period::Custom {
            start_ms: twenty_days_ago,
            end_ms: five_days_ago,
        };
        let r_custom = report_at(&sb.state, custom, now).unwrap();
        assert_eq!(r_custom.totals.turns, 2);

        let csv = r_7d.csv(GroupBy::Provider);
        assert!(csv.starts_with("group,key,label,turns,"));
        assert!(csv.contains("provider,codex,Codex,1,2000,400,600,0,3000,1500,,"));
        assert!(
            csv.contains("provider,claude,Claude Agent,1,1000,500,200,100,1800,1500,0.050000,")
        );
    }

    #[test]
    fn old_records_without_cache_or_kind_fields_load() {
        let sb = Sandbox::new();
        let dir = sb.state.data_dir.join("runs/turns");
        fs::create_dir_all(&dir).unwrap();
        let legacy = serde_json::json!({
            "id": "legacy-1",
            "session": "s-old",
            "provider": "claude",
            "finished_at_ms": 1_765_000_000_000i64,
            "metrics": {
                "model": "claude-3-5-sonnet",
                "tokens": [300, 50],
                "duration_ms": 900,
                "limit_share": []
            },
            "outcome": {"stopped": "end_turn"},
            "cost": 0.02
        });
        fs::write(dir.join("run-legacy-1.json"), legacy.to_string()).unwrap();

        let rep = report_at(&sb.state, Period::All, 1_765_000_000_000).unwrap();
        assert_eq!(rep.totals.turns, 1);
        assert_eq!(rep.totals.input_tokens, 300);
        assert_eq!(rep.totals.output_tokens, 50);
        assert_eq!(rep.totals.cache_read_tokens, 0);
        assert_eq!(rep.totals.cache_write_tokens, 0);
        assert_eq!(rep.by_kind[0].key, "chat");
        assert_eq!(rep.by_repo[0].label, "Global");
    }

    #[test]
    fn costs_separate_reported_estimated_and_missing_without_inventing_prices() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;
        // Reported cost only (no price configured for this model)
        store
            .save_turn(&turn(
                "r1",
                "claude",
                TurnKind::Chat,
                Some("reported-only"),
                at,
                Some((1_000_000, 0)),
                Some(1.25),
            ))
            .unwrap();
        // Estimated cost only (user sets price for this model)
        let mut r2 = turn(
            "r2",
            "codex",
            TurnKind::Chat,
            Some("priced-model"),
            at,
            Some((1_000_000, 500_000)),
            None,
        );
        r2.metrics.cache_read = Some(2_000_000);
        r2.metrics.cache_write = Some(1_000_000);
        store.save_turn(&r2).unwrap();
        // Neither reported nor priced
        store
            .save_turn(&turn(
                "r3",
                "antigravity",
                TurnKind::Chat,
                Some("unpriced-model"),
                at,
                Some((500, 100)),
                None,
            ))
            .unwrap();

        // Empty pricing by default -> never invents estimated costs.
        let before = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(before.totals.reported_cost, Some(1.25));
        assert_eq!(before.totals.estimated_cost, None);

        let mut pricing = Pricing::default();
        pricing.models.insert(
            "priced-model".into(),
            ModelPrice {
                input: 3.0,
                output: 15.0,
                cache_read: 0.3,
                cache_write: 3.75,
            },
        );
        sb.state.set_usage_pricing(pricing).unwrap();

        let after = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(after.totals.reported_cost, Some(1.25));
        // 3.0 + 7.5 + 0.6 + 3.75 = 14.85
        let est = after.totals.estimated_cost.unwrap();
        assert!((est - 14.85).abs() < 1e-9, "got {est}");

        let by_model = |k: &str| after.by_model.iter().find(|r| r.key == k).unwrap();
        assert_eq!(by_model("reported-only").totals.reported_cost, Some(1.25));
        assert_eq!(by_model("reported-only").totals.estimated_cost, None);
        assert_eq!(by_model("priced-model").totals.reported_cost, None);
        assert!((by_model("priced-model").totals.estimated_cost.unwrap() - 14.85).abs() < 1e-9);
        assert_eq!(by_model("unpriced-model").totals.reported_cost, None);
        assert_eq!(by_model("unpriced-model").totals.estimated_cost, None);
    }

    #[test]
    fn repo_less_turns_use_global_store_and_cache_by_mtime() {
        let sb = Sandbox::new();
        let non_repo = sb.path("scratch-not-a-repo");
        fs::create_dir_all(&non_repo).unwrap();
        let s1 = Store::open(&sb.state, &non_repo).unwrap();
        let s2 = Store::open(&sb.state, Path::new("")).unwrap();
        let missing = Store::open(&sb.state, &sb.path("does-not-exist")).unwrap();
        let at = 1_765_000_000_000i64;

        s1.save_turn(&turn(
            "g1",
            "claude",
            TurnKind::Chat,
            Some("m1"),
            at,
            Some((100, 20)),
            None,
        ))
        .unwrap();
        s2.save_turn(&turn(
            "g2",
            "claude",
            TurnKind::Draft,
            Some("m1"),
            at + 1,
            Some((50, 10)),
            None,
        ))
        .unwrap();
        assert_eq!(missing.turns().unwrap().len(), 2);

        let first = report_at(&sb.state, Period::All, at + 1).unwrap();
        assert_eq!(first.totals.turns, 2);
        assert_eq!(first.by_repo.len(), 1);
        assert_eq!(first.by_repo[0].label, "Global");

        // Second call hits the mtime cache and returns identical results.
        let second = report_at(&sb.state, Period::All, at + 1).unwrap();
        assert_eq!(first, second);
        assert_eq!(sb.state.usage.entries.lock().unwrap().len(), 2);
    }

    #[test]
    fn from_dates_orders_reversed_dates_keeping_both_boundary_days() {
        let forward = Period::from_dates("2026-12-05", "2026-12-10").unwrap();
        let reversed = Period::from_dates("2026-12-10", "2026-12-05").unwrap();
        assert_eq!(reversed, forward);
        let Period::Custom { start_ms, end_ms } = reversed else {
            panic!("expected custom period");
        };
        assert_eq!(day_key(start_ms), "2026-12-05");
        assert_eq!(day_key(end_ms), "2026-12-10");
        assert_eq!(start_ms % DAY_MS, 0);
        assert_eq!(end_ms % DAY_MS, DAY_MS - 1);
    }

    #[test]
    fn sources_deduplicates_linked_worktrees_to_main_repo() {
        let sb = Sandbox::new();
        let ws = sb.path("ws");
        let main = ws.join("alpha");
        let wt = ws.join("alpha-wt");
        fs::create_dir_all(&main).unwrap();
        sb.git(&main, &["init", "-q"]);
        sb.commit(&main, "a.txt", "hi\n", "init");
        sb.git(
            &main,
            &["worktree", "add", "-qb", "wt", wt.to_str().unwrap()],
        );
        sb.state.add_folder(None, ws.display().to_string()).unwrap();

        let srcs = sources(&sb.state).unwrap();
        let repo_srcs: Vec<_> = srcs.iter().filter(|s| !s.repo_key.is_empty()).collect();
        assert_eq!(repo_srcs.len(), 1);
        assert_eq!(repo_srcs[0].repo_label, "alpha");
    }
}
