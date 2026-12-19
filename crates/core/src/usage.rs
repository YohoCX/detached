//! Token, cost, duration and limit-share aggregation over saved turn records.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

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

/// Date of the official provider price lists in `BUILTIN_PRICES`.
pub const BUILTIN_PRICES_AS_OF: &str = "2026-12-18";

const DAY_MS: i64 = 86_400_000;

/// USD per million tokens.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelPrice {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BuiltinPrice {
    pub id: &'static str,
    pub base: ModelPrice,
    /// Optional long-context tier: `(prompt_tokens_threshold, price)` applied when prompt > threshold.
    pub long: Option<(u64, ModelPrice)>,
}

impl BuiltinPrice {
    pub const fn price_for_prompt(&self, prompt_tokens: Option<u64>) -> ModelPrice {
        match (prompt_tokens, self.long) {
            (Some(tokens), Some((limit, long))) if tokens > limit => long,
            _ => self.base,
        }
    }
}

const fn mp(input: f64, output: f64, cache_read: f64, cache_write: f64) -> ModelPrice {
    ModelPrice {
        input,
        output,
        cache_read,
        cache_write,
    }
}

const fn flat(
    id: &'static str,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
) -> BuiltinPrice {
    BuiltinPrice {
        id,
        base: mp(input, output, cache_read, cache_write),
        long: None,
    }
}

const fn tiered(id: &'static str, base: ModelPrice, limit: u64, long: ModelPrice) -> BuiltinPrice {
    BuiltinPrice {
        id,
        base,
        long: Some((limit, long)),
    }
}

/// Built-in model rates (USD per 1M tokens) as of `BUILTIN_PRICES_AS_OF`.
pub const BUILTIN_PRICES: &[BuiltinPrice] = &[
    flat("claude-fable-5-2", 8.0, 40.0, 0.20, 10.0),
    flat("claude-mythos-5-2", 8.0, 40.0, 0.20, 10.0),
    flat("claude-fable-5-1", 10.0, 50.0, 0.25, 12.50),
    flat("claude-mythos-5-1", 10.0, 50.0, 0.25, 12.50),
    flat("claude-fable-5", 10.0, 50.0, 1.0, 12.50),
    flat("claude-opus-5-5", 4.0, 20.0, 0.20, 5.0),
    flat("claude-opus-5", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-8", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-7", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-6", 5.0, 25.0, 0.50, 6.25),
    flat("claude-opus-4-5", 5.0, 25.0, 0.50, 6.25),
    flat("claude-sonnet-5-5", 2.0, 10.0, 0.10, 2.50),
    flat("claude-sonnet-5", 2.0, 10.0, 0.20, 2.50),
    flat("claude-sonnet-4-6", 3.0, 15.0, 0.30, 3.75),
    tiered(
        "claude-haiku-5-5",
        mp(0.10, 0.50, 0.01, 0.125),
        100_000,
        mp(0.50, 2.50, 0.05, 0.625),
    ),
    flat("claude-haiku-4-5", 1.0, 5.0, 0.10, 1.25),
    flat("gpt-6.3-astra", 8.0, 40.0, 0.40, 0.0),
    tiered(
        "gpt-6.2-astra",
        mp(8.0, 40.0, 0.40, 0.0),
        272_000,
        mp(16.0, 60.0, 0.80, 0.0),
    ),
    tiered(
        "gpt-6.2-sol",
        mp(2.0, 10.0, 0.10, 0.0),
        272_000,
        mp(4.0, 15.0, 0.20, 0.0),
    ),
    tiered(
        "gpt-5.6-sol",
        mp(5.0, 30.0, 0.50, 0.0),
        272_000,
        mp(10.0, 45.0, 1.00, 0.0),
    ),
    flat("gpt-5.3-codex", 1.75, 14.0, 0.175, 0.0),
    flat("gemini-4-carbon", 4.0, 20.0, 0.20, 0.0),
    flat("gemini-4-neon", 3.0, 15.0, 0.15, 0.0),
    flat("gemini-4-hydrogen", 1.50, 7.50, 0.075, 0.0),
];

pub fn lookup_builtin(model: &str) -> Option<&'static BuiltinPrice> {
    let mut s = model.trim().to_ascii_lowercase();
    if s.is_empty() || s.starts_with('<') {
        return None;
    }
    if s.ends_with(']')
        && let Some(i) = s.rfind('[')
    {
        s.truncate(i);
        let len = s.trim_end().len();
        s.truncate(len);
    }
    let mut cur = s.as_str();
    loop {
        if let Some(found) = find_builtin_exact(cur) {
            return Some(found);
        }
        cur = strip_model_suffix(cur)?;
    }
}

fn find_builtin_exact(id: &str) -> Option<&'static BuiltinPrice> {
    let canonical = match id {
        "opus" => "claude-opus-5-5",
        "sonnet" => "claude-sonnet-5-5",
        "haiku" => "claude-haiku-5-5",
        "fable" => "claude-fable-5-2",
        "mythos" => "claude-mythos-5-2",
        _ => id,
    };
    BUILTIN_PRICES.iter().find(|p| p.id == canonical)
}

fn strip_model_suffix(s: &str) -> Option<&str> {
    for suffix in ["-high", "-low", "-medium", "-xhigh"] {
        if let Some(head) = s.strip_suffix(suffix) {
            return Some(head);
        }
    }
    if let Some((head, tail)) = s.rsplit_once('-')
        && tail.len() == 8
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(head);
    }
    let b = s.as_bytes();
    if b.len() > 11
        && b[b.len() - 11] == b'-'
        && b[b.len() - 6] == b'-'
        && b[b.len() - 3] == b'-'
        && b[b.len() - 10..b.len() - 6].iter().all(u8::is_ascii_digit)
        && b[b.len() - 5..b.len() - 3].iter().all(u8::is_ascii_digit)
        && b[b.len() - 2..].iter().all(u8::is_ascii_digit)
    {
        return Some(&s[..s.len() - 11]);
    }
    None
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pricing {
    /// User overrides: model id -> USD per million tokens. Overrides win over `BUILTIN_PRICES`.
    pub models: BTreeMap<String, ModelPrice>,
}

impl Pricing {
    pub fn price_for(&self, model: &str, prompt_tokens: Option<u64>) -> Option<ModelPrice> {
        if let Some(&price) = self.models.get(model) {
            return Some(price);
        }
        let builtin = lookup_builtin(model)?;
        Some(match self.models.get(builtin.id) {
            Some(&price) => price,
            None => builtin.price_for_prompt(prompt_tokens),
        })
    }

    pub fn estimate(&self, metrics: &Metrics) -> Option<f64> {
        // TurnRecord metrics sum tokens across all requests in a turn, so apply the base tier.
        self.estimate_with_prompt(metrics, None)
    }

    pub fn estimate_request(&self, metrics: &Metrics) -> Option<f64> {
        let prompt = metrics
            .tokens
            .map_or(0, |(i, _)| i)
            .saturating_add(metrics.cache_read.unwrap_or(0))
            .saturating_add(metrics.cache_write.unwrap_or(0));
        self.estimate_with_prompt(metrics, Some(prompt))
    }

    fn estimate_with_prompt(&self, metrics: &Metrics, prompt: Option<u64>) -> Option<f64> {
        let model = metrics.model.as_deref()?;
        if metrics.tokens.is_none() && metrics.cache_read.is_none() && metrics.cache_write.is_none()
        {
            return None;
        }
        let price = self.price_for(model, prompt)?;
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

const RETENTION: Duration = Duration::from_secs(90 * 86_400);

impl Cache {
    fn read_dir(&self, dir: &Path, out: &mut Vec<TurnRecord>) -> Result<()> {
        if store::no_links(dir).is_err() {
            return Ok(());
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.entries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|path, _| path.parent() != Some(dir));
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let cutoff = SystemTime::now().checked_sub(RETENTION);
        let mut scanned = Vec::new();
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
            if cutoff.is_some_and(|c| mtime < c) {
                let _ = fs::remove_file(&path);
                continue;
            }
            scanned.push((path, mtime, meta.len()));
        }

        let mut keep = HashSet::with_capacity(scanned.len());
        let mut misses = Vec::new();
        {
            let cache = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            for (path, mtime, len) in scanned {
                if let Some(hit) = cache.get(&path)
                    && hit.mtime == mtime
                    && hit.len == len
                {
                    out.push(hit.record.clone());
                    keep.insert(path);
                } else {
                    misses.push((path, mtime, len));
                }
            }
        }

        let mut loaded = Vec::with_capacity(misses.len());
        for (path, mtime, len) in misses {
            let Ok(bytes) = fs::read(&path) else { continue };
            let Ok(record) = serde_json::from_slice::<TurnRecord>(&bytes) else {
                continue;
            };
            out.push(record.clone());
            keep.insert(path.clone());
            loaded.push((path, CachedTurn { mtime, len, record }));
        }

        let mut cache = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|path, _| path.parent() != Some(dir) || keep.contains(path));
        cache.extend(loaded);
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

pub fn seen_models(core: &AppState) -> Result<Vec<String>> {
    let mut models = BTreeSet::new();
    for src in sources(core)? {
        let mut records = Vec::new();
        core.usage.read_dir(&src.turns_dir, &mut records)?;
        for rec in records {
            if let Some(m) = rec.metrics.model.filter(|m| !m.trim().is_empty()) {
                models.insert(m);
            }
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
    let mut sessions = HashMap::<String, SessionRow>::new();
    let mut days = BTreeMap::<String, DayRow>::new();
    let mut seen_turns = HashSet::<String>::new();

    let srcs = sources(core)?;
    let mut loaded: Vec<(usize, TurnRecord)> = Vec::new();
    for (src_idx, src) in srcs.iter().enumerate() {
        let mut records = Vec::new();
        core.usage.read_dir(&src.turns_dir, &mut records)?;
        for rec in records {
            if seen_turns.insert(rec.id.clone()) {
                loaded.push((src_idx, rec));
            }
        }
    }
    loaded.sort_by(|(_, a), (_, b)| (a.finished_at_ms, &a.id).cmp(&(b.finished_at_ms, &b.id)));

    let mut last_legacy_cost = HashMap::<String, f64>::new();
    for (src_idx, rec) in loaded {
        // Legacy Claude records stored cumulative session total_cost_usd; recover per-turn deltas.
        let reported = if rec.provider == "claude" && !rec.cost_per_turn {
            rec.cost
                .filter(|c| c.is_finite() && *c >= 0.0)
                .map(|total| {
                    let prev = last_legacy_cost.insert(rec.session.clone(), total);
                    match prev {
                        Some(p) if total >= p => total - p,
                        _ => total,
                    }
                })
        } else {
            rec.cost.filter(|c| c.is_finite() && *c >= 0.0)
        };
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
        report.totals.add(&rec, reported, est);
        providers
            .entry(rec.provider.clone())
            .or_default()
            .add(&rec, reported, est);
        let model_key = rec.metrics.model.clone().unwrap_or_default();
        models
            .entry(model_key)
            .or_default()
            .add(&rec, reported, est);
        repos
            .entry(src.repo_key.clone())
            .or_insert_with(|| (src.repo_label.clone(), Totals::default()))
            .1
            .add(&rec, reported, est);
        kinds.entry(rec.kind).or_default().add(&rec, reported, est);

        let day = day_key(rec.finished_at_ms);
        let day_row = days.entry(day.clone()).or_insert_with(|| DayRow {
            day,
            by_provider: BTreeMap::new(),
            totals: Totals::default(),
        });
        day_row.totals.add(&rec, reported, est);
        day_row
            .by_provider
            .entry(rec.provider.clone())
            .or_default()
            .add(&rec, reported, est);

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
        entry.totals.add(&rec, reported, est);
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
            cost_per_turn: true,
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
        assert_eq!(
            r_7d.totals.limit_share.get("5h").map(WindowShare::latest),
            Some(4.0)
        );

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
    fn costs_separate_reported_estimated_and_unpriced_models() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;
        // Reported cost only (no built-in price for this model)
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
        // Estimated cost only (user sets override for unknown model)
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

        // Unknown models stay unpriced until configured.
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

    #[test]
    fn builtin_matching_handles_exact_aliases_suffixes_and_unknown() {
        // Exact ids, including fable-5's $1 cache read vs fable-5-1's $0.25.
        assert_eq!(
            lookup_builtin("claude-fable-5").unwrap().base.cache_read,
            1.0
        );
        assert_eq!(
            lookup_builtin("claude-fable-5-1").unwrap().base.cache_read,
            0.25
        );
        assert_eq!(lookup_builtin("gpt-5.3-codex").unwrap().base.input, 1.75);
        assert_eq!(
            lookup_builtin("gemini-4-hydrogen").unwrap().base.output,
            7.5
        );

        // CLI aliases.
        for (alias, want) in [
            ("opus", "claude-opus-5-5"),
            ("sonnet", "claude-sonnet-5-5"),
            ("haiku", "claude-haiku-5-5"),
            ("fable", "claude-fable-5-2"),
            ("mythos", "claude-mythos-5-2"),
            ("OPUS", "claude-opus-5-5"),
        ] {
            assert_eq!(lookup_builtin(alias).map(|b| b.id), Some(want), "{alias}");
        }

        // Dated, [1m] context, and effort suffixes.
        for (raw, want) in [
            ("claude-opus-5-5-20261101", "claude-opus-5-5"),
            ("claude-opus-5-5[1m]", "claude-opus-5-5"),
            ("claude-opus-5-5-20261101[1m]", "claude-opus-5-5"),
            ("opus[1m]", "claude-opus-5-5"),
            ("claude-sonnet-4-6 [1m]", "claude-sonnet-4-6"),
            ("gemini-4-neon-high", "gemini-4-neon"),
            ("gemini-4-neon-low", "gemini-4-neon"),
            ("gemini-4-neon-medium", "gemini-4-neon"),
            ("gpt-5.3-codex-2026-01-15", "gpt-5.3-codex"),
        ] {
            assert_eq!(lookup_builtin(raw).map(|b| b.id), Some(want), "{raw}");
        }

        // Synthetic and unknown stay unpriced.
        for unknown in ["", "<synthetic>", "codex-auto-review", "unknown-model"] {
            assert!(lookup_builtin(unknown).is_none(), "{unknown}");
        }
    }

    #[test]
    fn builtin_tiers_switch_on_request_prompt_while_turn_estimate_uses_base() {
        let pricing = Pricing::default();
        let req =
            |model: &str, input: u64, output: u64, cache_read: u64, cache_write: u64| Metrics {
                model: Some(model.into()),
                tokens: Some((input, output)),
                cache_read: Some(cache_read),
                cache_write: Some(cache_write),
                duration_ms: 0,
                limit_share: vec![],
            };

        // claude-haiku-5-5: threshold at 100k total prompt (input + cache_read + cache_write).
        let at_limit = req("claude-haiku-5-5", 40_000, 10_000, 50_000, 10_000); // 100k
        let over_limit = req("claude-haiku-5-5", 40_001, 10_000, 50_000, 10_000); // 100,001
        let c_base = pricing.estimate_request(&at_limit).unwrap();
        let c_long = pricing.estimate_request(&over_limit).unwrap();
        // Base: (40k*0.1 + 10k*0.5 + 50k*0.01 + 10k*0.125) / 1M = 0.01075
        assert!((c_base - 0.01075).abs() < 1e-9, "got {c_base}");
        // Long: 5x base on 40_001 input = (40001*0.5 + 10000*2.5 + 50000*0.05 + 10000*0.625) / 1M = 0.0537505
        assert!((c_long - 0.0537505).abs() < 1e-9, "got {c_long}");
        // Turn-level estimate uses base tier even when cumulative prompt exceeds 100k.
        let c_turn = pricing.estimate(&over_limit).unwrap();
        let want_turn =
            (40_001.0 * 0.10 + 10_000.0 * 0.50 + 50_000.0 * 0.01 + 10_000.0 * 0.125) / 1_000_000.0;
        assert!((c_turn - want_turn).abs() < 1e-9, "got {c_turn}");

        // 272k tiered GPT models vs gpt-6.3-astra (flat).
        let sol_base = pricing
            .estimate_request(&req("gpt-6.2-sol", 272_000, 0, 0, 0))
            .unwrap();
        let sol_long = pricing
            .estimate_request(&req("gpt-6.2-sol", 272_001, 0, 0, 0))
            .unwrap();
        assert!((sol_base - 0.544).abs() < 1e-9);
        assert!((sol_long - 272_001.0 * 4.0 / 1_000_000.0).abs() < 1e-9);

        assert_eq!(
            pricing
                .price_for("gpt-6.2-astra", Some(272_001))
                .unwrap()
                .input,
            16.0
        );
        assert_eq!(
            pricing
                .price_for("gpt-5.6-sol", Some(272_001))
                .unwrap()
                .output,
            45.0
        );
        assert_eq!(
            pricing
                .price_for("gpt-6.3-astra", Some(500_000))
                .unwrap()
                .input,
            8.0
        );
    }

    #[test]
    fn an_override_of_a_base_id_prices_its_aliases_and_suffixed_ids() {
        let rate = mp(1.0, 2.0, 0.5, 0.25);
        let pricing = Pricing {
            models: BTreeMap::from([("claude-opus-5-5".to_string(), rate)]),
        };
        for model in ["opus", "claude-opus-5-5-20261101", "claude-opus-5-5[1m]"] {
            assert_eq!(
                pricing.price_for(model, Some(1_000_000)),
                Some(rate),
                "{model}"
            );
        }
        let own = mp(9.0, 9.0, 9.0, 9.0);
        let pricing = Pricing {
            models: BTreeMap::from([("claude-opus-5-5".to_string(), rate), ("opus".into(), own)]),
        };
        assert_eq!(pricing.price_for("opus", None), Some(own));
    }

    #[test]
    fn reported_cost_wins_over_estimate_and_override_wins_over_builtin() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;

        // Reported cost present on a built-in model -> only reported_cost is recorded.
        store
            .save_turn(&turn(
                "rep",
                "claude",
                TurnKind::Chat,
                Some("claude-opus-5-5"),
                at,
                Some((1_000_000, 0)),
                Some(1.50),
            ))
            .unwrap();
        // No reported cost on a built-in model -> estimated from built-in ($2 in + $10 out).
        store
            .save_turn(&turn(
                "est",
                "codex",
                TurnKind::Chat,
                Some("gpt-6.2-sol"),
                at,
                Some((1_000_000, 1_000_000)),
                None,
            ))
            .unwrap();
        // Synthetic stays unpriced.
        store
            .save_turn(&turn(
                "syn",
                "claude",
                TurnKind::Chat,
                Some("<synthetic>"),
                at,
                Some((1_000_000, 0)),
                None,
            ))
            .unwrap();

        assert_eq!(
            seen_models(&sb.state).unwrap(),
            vec!["<synthetic>", "claude-opus-5-5", "gpt-6.2-sol"]
        );

        let before = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(before.totals.reported_cost, Some(1.50));
        assert!((before.totals.estimated_cost.unwrap() - 12.0).abs() < 1e-9);
        let opus_row = before
            .by_model
            .iter()
            .find(|r| r.key == "claude-opus-5-5")
            .unwrap();
        assert_eq!(opus_row.totals.reported_cost, Some(1.50));
        assert_eq!(opus_row.totals.estimated_cost, None);
        let syn_row = before
            .by_model
            .iter()
            .find(|r| r.key == "<synthetic>")
            .unwrap();
        assert_eq!(syn_row.totals.reported_cost, None);
        assert_eq!(syn_row.totals.estimated_cost, None);

        // User override beats built-in table, while reported cost still wins on the Claude turn.
        let mut pricing = Pricing::default();
        pricing
            .models
            .insert("gpt-6.2-sol".into(), mp(20.0, 30.0, 0.0, 0.0));
        pricing
            .models
            .insert("claude-opus-5-5".into(), mp(99.0, 99.0, 0.0, 0.0));
        sb.state.set_usage_pricing(pricing).unwrap();

        let after = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(after.totals.reported_cost, Some(1.50));
        assert!((after.totals.estimated_cost.unwrap() - 50.0).abs() < 1e-9);
    }

    #[test]
    fn repairs_legacy_claude_cumulative_costs_and_keeps_per_turn_records() {
        let sb = Sandbox::new();
        let dir = sb.state.data_dir.join("runs/turns");
        fs::create_dir_all(&dir).unwrap();
        let now = 1_765_000_000_000i64;
        let today = day_start_ms(now) + 3_600_000;
        let old = today - 10 * DAY_MS;

        let write_legacy = |id: &str, session: &str, at: i64, cost: f64| {
            let json = serde_json::json!({
                "id": id,
                "session": session,
                "provider": "claude",
                "finished_at_ms": at,
                "metrics": { "model": "claude-opus-5-5", "tokens": [50, 20], "duration_ms": 100, "limit_share": [] },
                "outcome": {"stopped": "end_turn"},
                "cost": cost
            });
            fs::write(dir.join(format!("run-{id}.json")), json.to_string()).unwrap();
        };

        // Session A: monotonic cumulative cost -> sum must be max (90.66), not 201.77.
        for (i, c) in [2.06, 9.10, 9.66, 90.29, 90.66].into_iter().enumerate() {
            write_legacy(&format!("a{i}"), "sess-a", today + i as i64, c);
        }
        // Session B: counter drop to 0 then restart -> 1.25 + 0.0 + 1.11 + 0.39 = 2.75.
        for (i, c) in [1.25, 0.0, 1.11, 1.50].into_iter().enumerate() {
            write_legacy(&format!("b{i}"), "sess-b", today + 10 + i as i64, c);
        }
        // Session C: spans period boundary (10.0 ten days ago, 12.0 today -> today is 2.0).
        write_legacy("c0", "sess-c", old, 10.0);
        write_legacy("c1", "sess-c", today + 20, 12.0);

        // Session D: new per-turn records (0.50 + 0.50 = 1.00).
        let store = Store::open_global(&sb.state).unwrap();
        for i in 0..2 {
            let mut rec = turn(
                &format!("d{i}"),
                "claude",
                TurnKind::Chat,
                Some("claude-opus-5-5"),
                today + 30 + i,
                Some((50, 20)),
                Some(0.50),
            );
            rec.session = "sess-d".into();
            store.save_turn(&rec).unwrap();
        }

        let all = report_at(&sb.state, Period::All, now).unwrap();
        let all_cost = all.totals.reported_cost.unwrap();
        assert!(
            (all_cost - (90.66 + 2.75 + 12.0 + 1.0)).abs() < 1e-6,
            "got {all_cost}"
        );

        let rep_today = report_at(&sb.state, Period::Today, now).unwrap();
        let today_cost = rep_today.totals.reported_cost.unwrap();
        assert!(
            (today_cost - (90.66 + 2.75 + 2.0 + 1.0)).abs() < 1e-6,
            "got {today_cost}"
        );
    }

    #[test]
    fn groups_limit_shares_by_reset_period_and_caps_each_period_at_100() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;
        for (id, resets_at_ms, percent) in [
            ("p1a", 1_000u64, 80.0),
            ("p1b", 1_000, 50.0),
            ("p2a", 2_000, 25.0),
            ("p2b", 2_000, 16.0),
        ] {
            let mut rec = turn(id, "claude", TurnKind::Chat, None, at, Some((10, 5)), None);
            rec.metrics.limit_share = vec![LimitShare {
                window: "5h".into(),
                percent,
                resets_at_ms,
            }];
            store.save_turn(&rec).unwrap();
        }
        let rep = report_at(&sb.state, Period::All, at).unwrap();
        let share = rep.totals.limit_share.get("5h").unwrap();
        assert_eq!(share.count(), 2);
        assert_eq!(share.latest(), 41.0);
        assert_eq!(share.max(), 100.0);
    }

    #[test]
    fn tracks_prompt_tokens_and_unrecorded_cache_by_provider() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;

        let mut claude_new = turn(
            "c1",
            "claude",
            TurnKind::Chat,
            None,
            at,
            Some((100, 50)),
            None,
        );
        claude_new.metrics.cache_read = Some(9_000);
        claude_new.metrics.cache_write = Some(900);
        store.save_turn(&claude_new).unwrap();

        let claude_old = turn(
            "c2",
            "claude",
            TurnKind::Chat,
            None,
            at,
            Some((200, 40)),
            None,
        );
        store.save_turn(&claude_old).unwrap();

        let codex_old = turn(
            "x1",
            "codex",
            TurnKind::Chat,
            None,
            at,
            Some((50_000, 1_000)),
            None,
        );
        store.save_turn(&codex_old).unwrap();

        let rep = report_at(&sb.state, Period::All, at).unwrap();
        let claude = rep.by_provider.iter().find(|r| r.key == "claude").unwrap();
        assert_eq!(claude.totals.prompt_tokens(), 10_200);
        assert_eq!(claude.totals.cache_unrecorded_turns, 1);
        assert_eq!(claude.totals.input_includes_cache_turns, 0);

        let codex = rep.by_provider.iter().find(|r| r.key == "codex").unwrap();
        assert_eq!(codex.totals.prompt_tokens(), 50_000);
        assert_eq!(codex.totals.cache_unrecorded_turns, 0);
        assert_eq!(codex.totals.input_includes_cache_turns, 1);
    }

    #[test]
    fn cache_prunes_deleted_entries_recovers_poisoned_lock_and_deletes_old_files() {
        let sb = Sandbox::new();
        let store = Store::open_global(&sb.state).unwrap();
        let at = 1_765_000_000_000i64;
        for id in ["fresh", "deleted", "expired"] {
            store
                .save_turn(&turn(
                    id,
                    "claude",
                    TurnKind::Chat,
                    Some("claude-opus-5-5"),
                    at,
                    Some((100, 50)),
                    Some(0.1),
                ))
                .unwrap();
        }

        let initial = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(initial.totals.turns, 3);
        assert_eq!(sb.state.usage.entries.lock().unwrap().len(), 3);

        let dir = sb.state.data_dir.join("runs/turns");
        let fresh_path = dir.join("run-fresh.json");
        let deleted_path = dir.join("run-deleted.json");
        let expired_path = dir.join("run-expired.json");
        fs::remove_file(&deleted_path).unwrap();
        let old = SystemTime::now() - Duration::from_secs(91 * 86_400);
        fs::OpenOptions::new()
            .write(true)
            .open(&expired_path)
            .unwrap()
            .set_modified(old)
            .unwrap();

        std::thread::scope(|s| {
            let _ = s
                .spawn(|| {
                    let _guard = sb.state.usage.entries.lock().unwrap();
                    panic!("poison");
                })
                .join();
        });
        assert!(sb.state.usage.entries.is_poisoned());

        let after = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(after.totals.turns, 1);
        assert!(fresh_path.is_file());
        assert!(!expired_path.exists());
        assert_eq!(
            sb.state
                .usage
                .entries
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .len(),
            1
        );
    }
}
