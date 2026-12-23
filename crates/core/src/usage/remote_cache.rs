//! On-disk cache of each remote host's last usage report, kept with its timestamp.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Period, Report};
use crate::error::Result;
use crate::state::AppState;
use crate::store;

const MAX_PERIODS: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedReport {
    pub saved_at_ms: i64,
    pub report: Report,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct HostCache {
    #[serde(default)]
    by_period: BTreeMap<String, CachedReport>,
}

fn cache_path(core: &AppState, host_id: &str) -> Result<PathBuf> {
    let hash = blake3::hash(host_id.as_bytes()).to_hex();
    let dir = store::real_root(&core.data_dir)?
        .join("runs")
        .join("usage-remote");
    Ok(dir.join(format!("{hash}.json")))
}

pub fn save_remote_report(
    core: &AppState,
    host_id: &str,
    period: Period,
    report: &Report,
    saved_at_ms: i64,
) -> Result<()> {
    let _guard = core
        .usage
        .remote_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let path = cache_path(core, host_id)?;
    store::no_links(&path)?;
    let mut cache: HostCache = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    cache.by_period.insert(
        period.slug(),
        CachedReport {
            saved_at_ms,
            report: report.clone(),
        },
    );
    if cache.by_period.len() > MAX_PERIODS {
        let customs = (cache.by_period.iter()).filter(|(slug, _)| slug.contains("-to-"));
        let oldest = customs.min_by_key(|(_, cached)| cached.saved_at_ms);
        if let Some(slug) = oldest.map(|(slug, _)| slug.clone()) {
            cache.by_period.remove(&slug);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    store::atomic(&path, &serde_json::to_vec(&cache)?)
}

pub fn load_remote_report(
    core: &AppState,
    host_id: &str,
    period: Period,
    now_ms: i64,
) -> Option<CachedReport> {
    let _guard = core
        .usage
        .remote_lock
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let path = cache_path(core, host_id).ok()?;
    store::no_links(&path).ok()?;
    let bytes = fs::read(&path).ok()?;
    let cache: HostCache = serde_json::from_slice(&bytes).ok()?;
    let start = |period: Period| period.bounds(now_ms).map_or(i64::MIN, |(start, _)| start);
    let mut found: Vec<_> = [Period::Today, Period::Days7, Period::Days30, Period::All]
        .into_iter()
        .filter(|wider| start(*wider) <= start(period))
        .chain([period])
        .filter_map(|p| Some((p == period, cache.by_period.get(&p.slug())?)))
        .collect();
    found.sort_by_key(|(_, cached)| std::cmp::Reverse(cached.saved_at_ms));
    let pricing = core.usage_pricing();
    found.into_iter().find_map(|(same, cached)| {
        let report = match cached.report.filter_period(period, now_ms, &pricing) {
            Some(report) => report,
            // An older host names no turns: its report cannot be cut to another period.
            None if same && cached.saved_at_ms >= start(period) => cached.report.clone(),
            None if same => Report::default(),
            None => return None,
        };
        Some(CachedReport {
            saved_at_ms: cached.saved_at_ms,
            report,
        })
    })
}
