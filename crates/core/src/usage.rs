//! Token, cost, duration and limit-share aggregation over saved turn records.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::adapters::PROVIDERS;
use crate::chat_index;
use crate::error::{Error, Result};
use crate::run_record::{TurnKind, TurnRecord};
use crate::sessions;
use crate::state::AppState;
use crate::store::{self, RepoStore};

mod global;
mod prices;
pub use prices::{
    BUILTIN_PRICES, BUILTIN_PRICES_AS_OF, BuiltinPrice, ModelPrice, Pricing, lookup_builtin,
};

/// Settings block for per-model token prices.
pub const BLOCK: &str = "usage";

const DAY_MS: i64 = 86_400_000;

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
            crate::utc::parse_date(s.trim())
                .ok_or_else(|| Error::Other(format!("Invalid date '{s}' (expected YYYY-MM-DD).")))
        };
        let (d1, d2) = (parse(start)?, parse(end)?);
        let (first, last) = (d1.min(d2), d1.max(d2));
        let start_ms = first.midnight().assume_utc().unix_timestamp() * 1_000;
        let end_ms = last.midnight().assume_utc().unix_timestamp() * 1_000 + DAY_MS - 1;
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
    Mission,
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
            Self::Mission => "mission",
            Self::Day => "day",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowShare {
    /// Reset timestamp (ms) -> share percent used in that period, capped at 100.
    pub periods: BTreeMap<u64, f64>,
}

impl WindowShare {
    fn add(&mut self, resets_at_ms: u64, percent: f64) {
        let entry = self.periods.entry(resets_at_ms).or_default();
        *entry = (*entry + percent).min(100.0);
    }

    pub fn latest(&self) -> f64 {
        self.periods.values().next_back().copied().unwrap_or(0.0)
    }

    pub fn max(&self) -> f64 {
        self.periods.values().copied().fold(0.0_f64, f64::max)
    }

    pub fn count(&self) -> usize {
        self.periods.len()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub turns: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub cache_unrecorded_turns: u64,
    #[serde(default)]
    pub input_includes_cache_turns: u64,
    pub duration_ms: u64,
    pub reported_cost: Option<f64>,
    pub estimated_cost: Option<f64>,
    pub limit_share: BTreeMap<String, WindowShare>,
}

impl Totals {
    pub fn prompt_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }

    pub fn total_tokens(&self) -> u64 {
        self.prompt_tokens().saturating_add(self.output_tokens)
    }

    fn add(&mut self, record: &TurnRecord, reported_cost: Option<f64>, estimated: Option<f64>) {
        self.turns = self.turns.saturating_add(1);
        if let Some((i, o)) = record.metrics.tokens {
            self.input_tokens = self.input_tokens.saturating_add(i);
            self.output_tokens = self.output_tokens.saturating_add(o);
            if record.metrics.cache_read.is_none() && record.metrics.cache_write.is_none() {
                if record.provider == "codex" {
                    self.input_includes_cache_turns =
                        self.input_includes_cache_turns.saturating_add(1);
                } else {
                    self.cache_unrecorded_turns = self.cache_unrecorded_turns.saturating_add(1);
                }
            }
        }
        if let Some(c) = record.metrics.cache_read {
            self.cache_read_tokens = self.cache_read_tokens.saturating_add(c);
        }
        if let Some(c) = record.metrics.cache_write {
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(c);
        }
        self.duration_ms = self.duration_ms.saturating_add(record.metrics.duration_ms);
        if let Some(c) = reported_cost.filter(|c| c.is_finite() && *c >= 0.0) {
            self.reported_cost = Some(self.reported_cost.unwrap_or(0.0) + c);
        } else if let Some(c) = estimated.filter(|c| c.is_finite() && *c >= 0.0) {
            self.estimated_cost = Some(self.estimated_cost.unwrap_or(0.0) + c);
        }
        for share in &record.metrics.limit_share {
            if share.percent.is_finite() && share.percent >= 0.0 {
                self.limit_share
                    .entry(share.window.clone())
                    .or_default()
                    .add(share.resets_at_ms, share.percent);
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
    #[serde(default)]
    pub by_mission: Vec<Row>,
    pub by_day: Vec<DayRow>,
}

impl Report {
    /// Every day from the first with a turn to the last, those without one too.
    pub fn each_day(&self) -> Vec<DayRow> {
        let at = |row: Option<&DayRow>| {
            let day = crate::utc::parse_date(&row?.day)?;
            Some(day.midnight().assume_utc().unix_timestamp() * 1_000)
        };
        let (Some(first), Some(last)) = (at(self.by_day.first()), at(self.by_day.last())) else {
            return vec![];
        };
        let mut rows = self.by_day.iter().peekable();
        let days = (first..=last).step_by(DAY_MS as usize).map(day_key);
        days.map(|day| {
            let spent = rows.next_if(|row| row.day == day).cloned();
            spent.unwrap_or(DayRow {
                day,
                by_provider: BTreeMap::new(),
                totals: Totals::default(),
            })
        })
        .collect()
    }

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
            GroupBy::Mission => {
                for r in &self.by_mission {
                    push(&r.key, &r.label, &r.totals);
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
    repo: Option<(String, String)>,
    record: TurnRecord,
}

#[derive(Default)]
pub struct Cache {
    entries: Mutex<HashMap<PathBuf, CachedTurn>>,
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

pub fn seen_models(core: &AppState) -> Result<Vec<String>> {
    let mut models = BTreeSet::new();
    for (_, rec) in global::load_all(core)?.1 {
        if let Some(m) = rec.metrics.model.filter(|m| !m.trim().is_empty()) {
            models.insert(m);
        }
    }
    Ok(models.into_iter().collect())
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
    let mut chats = HashMap::<String, SessionRow>::new();
    let mut missions = BTreeMap::<Option<String>, Totals>::new();
    let mut days = BTreeMap::<String, DayRow>::new();

    let (srcs, loaded) = global::load_all(core)?;

    let mut last_legacy_cost = HashMap::<String, f64>::new();
    for (src_idx, rec) in loaded {
        let reported = turn_cost(&rec, &mut last_legacy_cost);
        if let Some((start, end)) = bounds
            && (rec.finished_at_ms < start || rec.finished_at_ms > end)
        {
            continue;
        }
        let est = if reported.is_some() {
            None
        } else {
            pricing.estimate(&rec.metrics)
        };
        let src = &srcs[src_idx];
        let add = |totals: &mut Totals| totals.add(&rec, reported, est);
        add(&mut report.totals);
        add(providers.entry(rec.provider.clone()).or_default());
        add(models
            .entry(rec.metrics.model.clone().unwrap_or_default())
            .or_default());
        add(&mut repos
            .entry(src.repo_key.clone())
            .or_insert_with(|| (src.repo_label.clone(), Totals::default()))
            .1);
        add(kinds.entry(rec.kind).or_default());

        let entry = index.get(&rec.session);
        let mission = rec
            .mission
            .as_ref()
            .or_else(|| Some(&entry?.home.as_ref()?.session))
            .filter(|id| *id != sessions::MAIN);
        add(missions.entry(mission.cloned()).or_default());

        let day = day_key(rec.finished_at_ms);
        let day_row = days.entry(day.clone()).or_insert_with(|| DayRow {
            day,
            by_provider: BTreeMap::new(),
            totals: Totals::default(),
        });
        add(&mut day_row.totals);
        add(day_row.by_provider.entry(rec.provider.clone()).or_default());

        let session = chats
            .entry(rec.session.clone())
            .or_insert_with(|| session_row(&rec, src, entry));
        session.last_at_ms = session.last_at_ms.max(rec.finished_at_ms);
        add(&mut session.totals);
    }

    report.by_provider = rows(providers.into_iter().map(|(key, totals)| Row {
        label: provider_label(&key),
        key,
        totals,
    }));
    report.by_model = rows(models.into_iter().map(|(key, totals)| Row {
        label: if key.is_empty() {
            "Unknown".into()
        } else {
            key.clone()
        },
        key,
        totals,
    }));
    report.by_repo =
        rows(
            repos
                .into_iter()
                .map(|(key, (label, totals))| Row { key, label, totals }),
        );
    report.by_kind = rows(kinds.into_iter().map(|(kind, totals)| Row {
        key: kind.as_str().into(),
        label: kind.label().into(),
        totals,
    }));
    let names = sessions::ledger::names(core)?;
    report.by_mission = rows(missions.into_iter().map(|(id, totals)| Row {
        label: id.as_ref().map_or_else(
            || "No mission".into(),
            |id| names.get(id).cloned().unwrap_or_else(|| short_id(id)),
        ),
        key: id.unwrap_or_default(),
        totals,
    }));
    report.by_session = chats.into_values().collect();
    report.by_session.sort_by(|a, b| {
        b.totals
            .total_tokens()
            .cmp(&a.totals.total_tokens())
            .then_with(|| b.last_at_ms.cmp(&a.last_at_ms))
    });
    report.by_day = days.into_values().collect();
    Ok(report)
}

/// Legacy Claude records hold the session's cost so far: the turn's own is the difference.
fn turn_cost(rec: &TurnRecord, last: &mut HashMap<String, f64>) -> Option<f64> {
    let cost = rec.cost.filter(|c| c.is_finite() && *c >= 0.0)?;
    if rec.provider != "claude" || rec.cost_per_turn {
        return Some(cost);
    }
    let before = last.insert(rec.session.clone(), cost);
    Some(before.filter(|b| cost >= *b).map_or(cost, |b| cost - b))
}

/// The largest first.
fn rows(rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let mut rows: Vec<_> = rows.collect();
    rows.sort_by_key(|r| std::cmp::Reverse(r.totals.total_tokens()));
    rows
}

fn session_row(rec: &TurnRecord, src: &Source, entry: Option<&chat_index::Entry>) -> SessionRow {
    let title = entry
        .and_then(|e| {
            e.title
                .as_deref()
                .or_else(|| e.home.as_ref().and_then(|h| h.title.as_deref()))
        })
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| short_id(&rec.session), str::to_owned);
    let repo_known = !src.repo_key.is_empty();
    SessionRow {
        id: rec.session.clone(),
        title,
        provider: rec.provider.clone(),
        repo: repo_known.then(|| src.repo_label.clone()),
        cwd: entry
            .and_then(|e| e.cwd.clone())
            .or_else(|| repo_known.then(|| src.repo_key.clone())),
        last_at_ms: rec.finished_at_ms,
        totals: Totals::default(),
    }
}

fn day_start_ms(ms: i64) -> i64 {
    ms.div_euclid(DAY_MS) * DAY_MS
}

pub fn today_iso() -> String {
    day_key(crate::os::now_ms() as i64)
}

fn day_key(ms: i64) -> String {
    crate::utc::from_millis(ms).map_or_else(
        || "1970-01-01".into(),
        |d| crate::utc::format_date(d.date()),
    )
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
mod tests;
