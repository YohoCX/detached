use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;

use serde::{Deserialize, Serialize};

use crate::backend::{Account, Limit};
use crate::error::Result;
use crate::state::AppState;

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Snapshot(BTreeMap<String, Provider>);

#[derive(Default, Deserialize, Serialize)]
struct Provider {
    current: String,
    accounts: BTreeMap<String, Vec<Limit>>,
}

impl Snapshot {
    pub fn load(core: &AppState) -> Result<Self> {
        match fs::read(core.data_dir.join("limits.json")) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn windows(&self, provider: &str, account: Option<&Account>) -> &[Limit] {
        self.0
            .get(provider)
            .and_then(|entry| entry.accounts.get(&key(account)))
            .map_or(&[], Vec::as_slice)
    }

    pub fn current(&self, provider: &str) -> &[Limit] {
        self.0
            .get(provider)
            .and_then(|entry| entry.accounts.get(&entry.current))
            .map_or(&[], Vec::as_slice)
    }
}

fn key(account: Option<&Account>) -> String {
    match account {
        Some(a) => match a.email.as_deref().filter(|s| !s.is_empty()) {
            Some(email) => format!("email:{}", email.to_ascii_lowercase()),
            None => format!("plan:{}", a.plan),
        },
        None => String::new(),
    }
}

fn edit(core: &AppState, change: impl FnOnce(&mut Snapshot) -> bool) -> Result<()> {
    let _lock = core.limits_lock.lock().unwrap();
    let mut snapshot = Snapshot::load(core)?;
    if change(&mut snapshot) {
        fs::create_dir_all(&core.data_dir)?;
        crate::store::atomic(
            &core.data_dir.join("limits.json"),
            &serde_json::to_vec(&snapshot)?,
        )?;
    }
    Ok(())
}

pub fn select(core: &AppState, provider: &str, account: Option<&Account>) -> Result<()> {
    let key = key(account);
    edit(core, |snapshot| {
        let entry = snapshot.0.entry(provider.into()).or_default();
        if entry.current == key {
            return false;
        }
        entry.current = key;
        true
    })
}

pub fn record(
    core: &AppState,
    provider: &str,
    account: Option<&Account>,
    windows: &[Limit],
) -> Result<Vec<Limit>> {
    if windows.is_empty() {
        return Ok(Vec::new());
    }
    let mut previous = Vec::new();
    edit(core, |snapshot| {
        let saved = snapshot
            .0
            .entry(provider.into())
            .or_default()
            .accounts
            .entry(key(account))
            .or_default();
        previous = saved.clone();
        merge(saved, windows)
    })?;
    Ok(previous)
}

fn full(limit: &Limit, now: u64) -> bool {
    limit.used >= 100. && limit.resets.is_none_or(|reset| reset > now)
}

pub fn used_up(windows: &[Limit], now: u64) -> bool {
    windows.iter().any(|l| full(l, now))
}

/// When the full windows reset: the latest reset, while each full one has one after `now`.
pub fn reset(windows: &[Limit], now: u64) -> Option<u64> {
    windows
        .iter()
        .filter(|l| full(l, now))
        .try_fold(0, |latest, limit| Some(latest.max(limit.resets?)))
        .filter(|&latest| latest != 0)
}

pub fn reset_time(at: u64) -> String {
    i64::try_from(at)
        .ok()
        .and_then(crate::utc::from_millis)
        .map_or_else(
            || format!("{at} ms since the epoch"),
            crate::utc::format_utc,
        )
}

pub fn merge(saved: &mut Vec<Limit>, windows: &[Limit]) -> bool {
    let mut changed = false;
    for window in windows.iter().filter(|l| l.used.is_finite()) {
        if let Some(prior) = saved.iter_mut().find(|l| l.name == window.name) {
            if prior.read_at <= window.read_at && prior != window {
                *prior = window.clone();
                changed = true;
            }
        } else {
            saved.push(window.clone());
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn windows_survive_reload_and_stay_with_their_provider_and_account() {
        let sb = Sandbox::new();
        let account = |email: &str| Account {
            plan: "Pro".into(),
            email: Some(email.into()),
        };
        let (one, two) = (account("one@example.com"), account("two@example.com"));
        let sample = |name: &str, used, read_at| Limit {
            name: name.into(),
            used,
            resets: Some(500),
            read_at,
        };
        let (hour, week) = (sample("5h", 12., 100), sample("Week", 90., 200));
        let core = &sb.state;
        select(core, "claude", Some(&one)).unwrap();
        record(core, "claude", Some(&one), &[hour.clone(), week.clone()]).unwrap();

        select(core, "claude", Some(&two)).unwrap();
        assert!(Snapshot::load(core).unwrap().current("claude").is_empty());
        record(core, "claude", Some(&two), std::slice::from_ref(&hour)).unwrap();
        record(core, "codex", Some(&one), std::slice::from_ref(&week)).unwrap();

        let next = sample("5h", 17., 300);
        let prev = record(core, "claude", Some(&one), std::slice::from_ref(&next)).unwrap();
        assert_eq!(prev, [hour.clone(), week.clone()]);
        let prev = record(core, "claude", Some(&one), std::slice::from_ref(&hour)).unwrap();
        assert_eq!(prev, [next.clone(), week.clone()]);
        assert!(record(core, "claude", Some(&one), &[]).unwrap().is_empty());
        let snapshot = Snapshot::load(core).unwrap();
        assert_eq!(snapshot.current("claude"), [hour]);
        assert_eq!(snapshot.windows("claude", Some(&one)), [next, week.clone()]);
        assert_eq!(snapshot.windows("codex", Some(&one)), [week]);
    }
}
