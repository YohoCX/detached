use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;

use serde::{Deserialize, Serialize};

use crate::backend::{Account, Cause, Failure};
use crate::error::Result;
use crate::state::AppState;

/// A plan limit's window, as `/usage` shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    /// "5h", "Week", or a model's weekly window by its name.
    pub name: String,
    /// Percent of the window used.
    pub used: f64,
    /// Milliseconds since the epoch.
    pub resets: Option<u64>,
    /// Milliseconds since the epoch when the provider reported this window.
    pub read_at: u64,
    /// Lower-case parts of the ids of the models it counts; empty for all models.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub of: Vec<String>,
    /// Reported as turned off by the provider; `merge` drops a saved window with this name.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

/// Names of model groups that a limit saved without `of` may carry.
const FAMILIES: [&str; 7] = [
    "claude", "gpt", "gemini", "fable", "opus", "sonnet", "haiku",
];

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

/// Whether `limit` counts `model`; `None` is an agent's default one that is not known by name.
pub fn covers(limit: &Limit, model: Option<&str>) -> bool {
    let name = limit.name.to_ascii_lowercase();
    let model = model.unwrap_or_default().trim().to_ascii_lowercase();
    let counts = |part: &str| match model.as_str() {
        "" | "default" => matches!(name.as_str(), "5h" | "week"),
        model => model.contains(part),
    };
    if !limit.of.is_empty() {
        return limit.of.iter().any(|part| counts(part));
    }
    let mut named = FAMILIES.into_iter().filter(|f| name.contains(f)).peekable();
    named.peek().is_none() || named.any(counts)
}

fn full(limit: &Limit, model: Option<&str>, now: u64) -> bool {
    !limit.disabled
        && covers(limit, model)
        && limit.used >= 100.
        && limit.resets.is_none_or(|reset| reset > now)
}

pub fn used_up(windows: &[Limit], model: Option<&str>, now: u64) -> bool {
    windows.iter().any(|l| full(l, model, now))
}

/// When the full windows that count `model` reset: the latest reset, while each has one after `now`.
pub fn reset(windows: &[Limit], model: Option<&str>, now: u64) -> Option<u64> {
    windows
        .iter()
        .filter(|l| full(l, model, now))
        .try_fold(0, |latest, limit| Some(latest.max(limit.resets?)))
        .filter(|&latest| latest != 0)
}

/// Says on a failure when the used up limit that caused it resets, if `windows` tell.
pub fn date(failure: &mut Failure, windows: &[Limit], model: Option<&str>) {
    if failure.cause == Some(Cause::UsageLimitExceeded)
        && let Some(resets) = reset(windows, model, crate::os::now_ms())
    {
        failure.cause = Some(Cause::RateLimited { resets });
    }
}

/// Local time, for a person.
pub fn reset_time(at: u64) -> String {
    match i64::try_from(at / 1_000) {
        Ok(secs) => crate::utc::at(secs, crate::os::now()),
        Err(_) => format!("{at} ms since the epoch"),
    }
}

pub fn merge(saved: &mut Vec<Limit>, windows: &[Limit]) -> bool {
    let mut changed = false;
    for window in windows {
        if window.disabled {
            let before = saved.len();
            saved.retain(|l| !(l.name == window.name && l.read_at <= window.read_at));
            changed |= saved.len() != before;
            continue;
        }
        if !window.used.is_finite() {
            continue;
        }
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
            of: vec![],
            disabled: false,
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

    #[test]
    fn covers_and_reset_scope_limits_by_model_and_default() {
        let limit = |name: &str, used, of: &[&str], resets| Limit {
            name: name.into(),
            used,
            resets,
            read_at: 10,
            of: of.iter().map(|&s| s.into()).collect(),
            disabled: false,
        };
        let agy = [
            limit("Week", 70., &["gemini"], Some(1000)),
            limit("5h", 1., &["gemini"], Some(500)),
            limit(
                "Claude and GPT models",
                100.,
                &["claude", "gpt"],
                Some(2000),
            ),
        ];
        assert!(covers(&agy[0], Some("gemini-4-neon")));
        assert!(covers(&agy[0], None));
        assert!(!covers(&agy[0], Some("claude-opus-5-6")));
        assert!(covers(&agy[2], Some("claude-opus-5-6")));
        assert!(covers(&agy[2], Some("gpt-6.2-sol")));
        assert!(!covers(&agy[2], None));
        assert!(!used_up(&agy, Some("gemini-4-neon"), 100));
        assert!(!used_up(&agy, None, 100));
        assert_eq!(reset(&agy, Some("gemini-4-neon"), 100), None);
        assert!(used_up(&agy, Some("claude-opus-5-6"), 100));
        assert_eq!(reset(&agy, Some("claude-opus-5-6"), 100), Some(2000));

        let claude = [
            limit("5h", 20., &[], Some(500)),
            limit("Week", 40., &[], Some(1000)),
            limit("Fable", 100., &["fable"], Some(3000)),
        ];
        assert!(used_up(&claude, Some("claude-fable-5-2"), 100));
        assert_eq!(reset(&claude, Some("fable"), 100), Some(3000));
        assert!(!used_up(&claude, Some("claude-opus-5-6"), 100));
        assert!(!used_up(&claude, Some("opus"), 100));
        assert!(!used_up(&claude, None, 100));
        assert_eq!(reset(&claude, Some("claude-opus-5-6"), 100), None);
    }

    #[test]
    fn a_limit_saved_without_its_models_goes_by_its_name() {
        let limit: Limit =
            serde_json::from_str(r#"{"name":"5h","used":100.0,"resets":null,"read_at":1}"#)
                .unwrap();
        let named = |name: &str| Limit {
            name: name.into(),
            ..limit.clone()
        };
        for (name, model, counts) in [
            ("5h", "claude-opus-5-6", true),
            ("Week", "", true),
            ("Claude and GPT models", "gemini-4-neon", false),
            ("Claude and GPT models 5h", "Claude Opus 5.6", true),
            ("Claude and GPT models", "default", false),
            ("Fable", "claude-opus-5-6", false),
            ("Fable", "Claude-Fable-5-2[1m]", true),
            ("Fable", "", false),
            ("Something new", "claude-opus-5-6", true),
        ] {
            assert_eq!(covers(&named(name), Some(model)), counts, "{name} {model}");
        }
    }

    #[test]
    fn merge_drops_a_window_that_the_agent_now_reports_as_disabled() {
        let mut saved = vec![
            Limit {
                name: "Week".into(),
                used: 70.,
                resets: Some(1000),
                read_at: 100,
                of: vec!["gemini".into()],
                disabled: false,
            },
            Limit {
                name: "Claude and GPT models 5h".into(),
                used: 100.,
                resets: Some(500),
                read_at: 100,
                of: vec!["claude".into(), "gpt".into()],
                disabled: false,
            },
        ];
        // An older disabled report does not drop a newer saved window.
        let older = Limit {
            name: "Claude and GPT models 5h".into(),
            used: 0.,
            resets: None,
            read_at: 50,
            of: vec!["claude".into(), "gpt".into()],
            disabled: true,
        };
        assert!(!merge(&mut saved, std::slice::from_ref(&older)));
        assert_eq!(saved.len(), 2);

        // A newer disabled report removes the saved window and is not itself stored.
        let newer = Limit {
            read_at: 200,
            ..older
        };
        let unknown_disabled = Limit {
            name: "Never saved".into(),
            read_at: 200,
            ..newer.clone()
        };
        assert!(merge(&mut saved, &[newer.clone(), unknown_disabled]));
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].name, "Week");
        assert!(!merge(&mut saved, &[newer]));
    }
}
