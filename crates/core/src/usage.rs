//! Token, cost, duration and limit-share aggregation over saved turn records.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use time::{Date, Duration, Month, OffsetDateTime};

use crate::adapters::PROVIDERS;
use crate::chat_index;
use crate::error::{Error, Result};
use crate::run_record::{Metrics, TurnKind, TurnRecord};
use crate::sessions;
use crate::state::AppState;
use crate::store::{self, RepoStore};

mod global;
mod merge;
mod prices;
mod remote_cache;
pub use merge::merge_reports;
pub use prices::{
    BUILTIN_PRICES, BUILTIN_PRICES_AS_OF, BuiltinPrice, ModelPrice, Pricing, lookup_builtin,
};
pub use remote_cache::{CachedReport, load_remote_report, save_remote_report};

/// Settings block for per-model token prices.
pub const BLOCK: &str = "usage";

const DAY: i64 = 86_400;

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
        let today = date_of(now_ms);
        let last = |days: i64| Some(bounds_of(today - Duration::days(days - 1), today));
        match self {
            Self::Today => last(1),
            Self::Days7 => last(7),
            Self::Days30 => last(30),
            Self::All => None,
            Self::Custom { start_ms, end_ms } => Some((start_ms.min(end_ms), start_ms.max(end_ms))),
        }
    }

    /// The same days for a machine of any time zone.
    pub fn of_here(self) -> Self {
        match self.bounds(crate::os::now_ms() as i64) {
            Some((start_ms, end_ms)) => Self::Custom { start_ms, end_ms },
            None => self,
        }
    }

    pub fn from_dates(start: &str, end: &str) -> Result<Self> {
        let parse = |s: &str| {
            crate::utc::parse_date(s.trim())
                .ok_or_else(|| Error::Other(format!("Invalid date '{s}' (expected YYYY-MM-DD).")))
        };
        let (d1, d2) = (parse(start)?, parse(end)?);
        let (first, last) = (d1.min(d2), d1.max(d2));
        let (start_ms, end_ms) = bounds_of(first, last);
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
    #[serde(default)]
    pub unknown_cost_turns: u64,
    #[serde(default)]
    pub unpriced_turns: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpriced_models: Vec<String>,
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

    pub fn turns_without_cost(&self) -> u64 {
        self.unknown_cost_turns.saturating_add(self.unpriced_turns)
    }

    fn push_unpriced(&mut self, model: &str) {
        if let Err(pos) = self
            .unpriced_models
            .binary_search_by(|m| m.as_str().cmp(model))
        {
            self.unpriced_models.insert(pos, model.to_owned());
        }
    }

    fn add_item(&mut self, item: &TurnItem, estimated: Option<f64>) {
        self.turns = self.turns.saturating_add(1);
        if let Some((i, o)) = item.metrics.tokens {
            self.input_tokens = self.input_tokens.saturating_add(i);
            self.output_tokens = self.output_tokens.saturating_add(o);
            if item.metrics.cache_read.is_none() && item.metrics.cache_write.is_none() {
                if item.provider == "codex" {
                    self.input_includes_cache_turns =
                        self.input_includes_cache_turns.saturating_add(1);
                } else {
                    self.cache_unrecorded_turns = self.cache_unrecorded_turns.saturating_add(1);
                }
            }
        }
        if let Some(c) = item.metrics.cache_read {
            self.cache_read_tokens = self.cache_read_tokens.saturating_add(c);
        }
        if let Some(c) = item.metrics.cache_write {
            self.cache_write_tokens = self.cache_write_tokens.saturating_add(c);
        }
        self.duration_ms = self.duration_ms.saturating_add(item.metrics.duration_ms);
        if item.cost_unknown {
            self.unknown_cost_turns = self.unknown_cost_turns.saturating_add(1);
        } else if let Some(c) = item.reported_cost.filter(|c| c.is_finite() && *c >= 0.0) {
            self.reported_cost = Some(self.reported_cost.unwrap_or(0.0) + c);
        } else if let Some(c) = estimated.filter(|c| c.is_finite() && *c >= 0.0) {
            self.estimated_cost = Some(self.estimated_cost.unwrap_or(0.0) + c);
        } else if item.metrics.tokens.is_some()
            || item.metrics.cache_read.is_some()
            || item.metrics.cache_write.is_some()
        {
            self.unpriced_turns = self.unpriced_turns.saturating_add(1);
            if let Some(model) = item
                .metrics
                .model
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty())
            {
                self.push_unpriced(model);
            }
        }
        for share in &item.metrics.limit_share {
            if share.percent.is_finite() && share.percent >= 0.0 {
                self.limit_share
                    .entry(share.window.clone())
                    .or_default()
                    .add(share.resets_at_ms, share.percent);
            }
        }
    }

    pub fn add(&mut self, other: &Self) {
        self.turns = self.turns.saturating_add(other.turns);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(other.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.cache_unrecorded_turns = self
            .cache_unrecorded_turns
            .saturating_add(other.cache_unrecorded_turns);
        self.input_includes_cache_turns = self
            .input_includes_cache_turns
            .saturating_add(other.input_includes_cache_turns);
        self.unknown_cost_turns = self
            .unknown_cost_turns
            .saturating_add(other.unknown_cost_turns);
        self.unpriced_turns = self.unpriced_turns.saturating_add(other.unpriced_turns);
        for model in &other.unpriced_models {
            self.push_unpriced(model);
        }
        self.duration_ms = self.duration_ms.saturating_add(other.duration_ms);
        if let Some(c) = other.reported_cost.filter(|c| c.is_finite() && *c >= 0.0) {
            self.reported_cost = Some(self.reported_cost.unwrap_or(0.0) + c);
        }
        if let Some(c) = other.estimated_cost.filter(|c| c.is_finite() && *c >= 0.0) {
            self.estimated_cost = Some(self.estimated_cost.unwrap_or(0.0) + c);
        }
        for (window, share) in &other.limit_share {
            let entry = self.limit_share.entry(window.clone()).or_default();
            for (&resets_at_ms, &percent) in &share.periods {
                entry.add(resets_at_ms, percent);
            }
        }
    }

    /// Adds the sums of an older host, which names neither unknown costs nor models without a price.
    fn merge_from(&mut self, other: &Self) {
        let mut other = other.clone();
        // It prices the cached input of Codex's old turns in full.
        if other.input_includes_cache_turns > 0 {
            other.estimated_cost = None;
            other.unknown_cost_turns = other.input_includes_cache_turns;
        }
        self.add(&other);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TurnItem {
    pub id: String,
    pub session: String,
    pub session_title: String,
    pub provider: String,
    #[serde(default)]
    pub kind: TurnKind,
    pub finished_at_ms: i64,
    #[serde(default)]
    pub repo_key: String,
    #[serde(default)]
    pub repo_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mission_label: Option<String>,
    pub metrics: Metrics,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_cost: Option<f64>,
    #[serde(default)]
    pub cost_unknown: bool,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turns: Vec<TurnItem>,
}

impl Report {
    /// None for the report of an older host, which names no turns.
    fn filter_period(&self, period: Period, now_ms: i64, pricing: &Pricing) -> Option<Self> {
        if self.turns.is_empty() {
            return (self.totals.turns == 0).then(Self::default);
        }
        let bounds = period.bounds(now_ms);
        let items: Vec<TurnItem> = self
            .turns
            .iter()
            .filter(|item| {
                bounds.is_none_or(|(start, end)| {
                    item.finished_at_ms >= start && item.finished_at_ms <= end
                })
            })
            .cloned()
            .collect();
        Some(merge::build_report(items, pricing))
    }

    /// Every day from the first with a turn to the last, those without one too.
    pub fn each_day(&self) -> Vec<DayRow> {
        let day = |row: Option<&DayRow>| crate::utc::parse_date(&row?.day);
        let (Some(first), Some(last)) = (day(self.by_day.first()), day(self.by_day.last())) else {
            return vec![];
        };
        let mut rows = self.by_day.iter().peekable();
        let days = std::iter::successors(Some(first), |d| d.next_day());
        days.take_while(|d| *d <= last)
            .map(|day| {
                let day = crate::utc::format_date(day);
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
            "group,key,label,turns,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,total_tokens,duration_ms,reported_cost_usd,estimated_cost_usd,turns_without_cost\n",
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
                "{},{},{},{},{},{},{},{},{},{},{},{},{}",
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
                t.turns_without_cost(),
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
    remote_lock: Mutex<()>,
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

/// A record from before the cache was recorded; `cost_per_turn` came a version later.
fn lacks_cache(turn: &TurnRecord) -> bool {
    !turn.cost_per_turn
        && matches!(turn.provider.as_str(), "claude" | "codex")
        && turn.metrics.tokens.is_some()
        && turn.metrics.cache_read.is_none()
        && turn.metrics.cache_write.is_none()
}

fn workspace_of_path(path: &str, workspaces: &[crate::settings::Workspace]) -> Option<String> {
    let real = crate::os::real(Path::new(path));
    let real = real.to_string_lossy();
    let inside =
        |candidate: &str, folder: &str| crate::any_path::inside(candidate, folder).is_some();
    let mut best: Option<(usize, &str)> = None;
    for ws in workspaces {
        let excluded = ws
            .excluded_repos
            .iter()
            .any(|ex| inside(path, ex) || inside(&real, ex));
        if excluded {
            continue;
        }
        for folder in &ws.folders {
            let folder_real = crate::os::real(Path::new(folder));
            let folder_real = folder_real.to_string_lossy();
            if (inside(path, folder) || inside(&real, &folder_real))
                && best.is_none_or(|(was, _)| folder.len() > was)
            {
                best = Some((folder.len(), ws.id.as_str()));
            }
        }
    }
    best.map(|(_, id)| id.to_owned())
}

pub fn report_at(core: &AppState, period: Period, now_ms: i64) -> Result<Report> {
    let pricing = core.usage_pricing();
    let workspaces = core.get_settings().workspaces;
    let bounds = period.bounds(now_ms);
    let index = chat_index::index(core);
    let missions = sessions::ledger::missions(core)?;
    let (srcs, loaded) = global::load_all(core)?;

    let mut items = Vec::new();
    let mut last_legacy_cost = HashMap::<String, f64>::new();
    for (src_idx, rec) in loaded {
        let reported_cost = turn_cost(&rec, &mut last_legacy_cost);
        if let Some((start, end)) = bounds
            && (rec.finished_at_ms < start || rec.finished_at_ms > end)
        {
            continue;
        }
        let src = &srcs[src_idx];
        let entry = index.get(&rec.session);
        let mission_id = rec
            .mission
            .as_ref()
            .or_else(|| Some(&entry?.home.as_ref()?.session))
            .filter(|id| *id != sessions::MAIN)
            .cloned();
        let mission_label = mission_id.as_ref().map(|id| {
            missions
                .get(id)
                .map_or_else(|| short_id(id), |(name, _)| name.clone())
        });
        let session_title = entry
            .and_then(|e| {
                e.title
                    .as_deref()
                    .or_else(|| e.home.as_ref().and_then(|h| h.title.as_deref()))
            })
            .filter(|s| !s.trim().is_empty())
            .map_or_else(|| short_id(&rec.session), str::to_owned);
        let repo_known = !src.repo_key.is_empty();
        let cwd = entry
            .and_then(|e| e.cwd.clone())
            .or_else(|| repo_known.then(|| src.repo_key.clone()));
        let workspace = entry
            .and_then(|e| e.home.as_ref().map(|h| h.workspace.clone()))
            .filter(|ws| !ws.is_empty())
            .or_else(|| {
                cwd.as_deref()
                    .and_then(|c| sessions::chat_owner(core, c).map(|(ws, _)| ws.to_owned()))
            })
            .or_else(|| {
                mission_id
                    .as_ref()
                    .and_then(|id| missions.get(id).map(|(_, ws)| ws.clone()))
                    .filter(|ws| !ws.is_empty())
            })
            .or_else(|| {
                cwd.as_deref()
                    .and_then(|c| workspace_of_path(c, &workspaces))
            })
            .or_else(|| {
                repo_known
                    .then(|| workspace_of_path(&src.repo_key, &workspaces))
                    .flatten()
            });
        let cost_unknown = reported_cost.is_none() && lacks_cache(&rec);
        items.push(TurnItem {
            id: rec.id,
            session: rec.session,
            session_title,
            provider: rec.provider,
            kind: rec.kind,
            finished_at_ms: rec.finished_at_ms,
            repo_key: src.repo_key.clone(),
            repo_label: src.repo_label.clone(),
            cwd,
            workspace,
            mission_id,
            mission_label,
            metrics: rec.metrics,
            reported_cost,
            cost_unknown,
        });
    }
    Ok(merge::build_report(items, &pricing))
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

/// The day of `ms` by this computer's clock.
fn date_of(ms: i64) -> Date {
    let tm = crate::os::local(ms.div_euclid(1_000));
    let month = Month::January.nth_next(tm.tm_mon as u8);
    Date::from_calendar_date(tm.tm_year + 1900, month, tm.tm_mday as u8)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH.date())
}

/// The first moment of `day`: a day may have 23 or 25 hours, or begin at one o'clock.
fn day_start_ms(day: Date) -> i64 {
    let utc = day.midnight().assume_utc().unix_timestamp();
    let (mut from, mut to) = (utc - DAY, utc + DAY);
    while from < to {
        let mid = from.midpoint(to);
        match date_of(mid * 1_000) < day {
            true => from = mid + 1,
            false => to = mid,
        }
    }
    from * 1_000
}

fn bounds_of(first: Date, last: Date) -> (i64, i64) {
    let after = last.saturating_add(Duration::DAY);
    (day_start_ms(first), day_start_ms(after) - 1)
}

pub fn today_iso() -> String {
    day_key(crate::os::now_ms() as i64)
}

fn day_key(ms: i64) -> String {
    crate::utc::format_date(date_of(ms))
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

    pub fn edit_usage_pricing(&self, edit: impl FnOnce(&mut Pricing)) -> Result<()> {
        self.change_block(BLOCK, edit).map(drop)
    }
}

#[cfg(test)]
mod tests;
