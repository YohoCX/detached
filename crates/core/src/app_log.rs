//! Persisted app log: the last 200 errors and warnings in the data directory, redacted.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::{redact, store};

pub const MAX_ENTRIES: usize = 200;
const FILE: &str = "app-log.jsonl";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Info,
    Warn,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub level: Level,
    #[serde(default)]
    pub text: String,
    #[serde(default = "one")]
    pub count: u32,
}

fn one() -> u32 {
    1
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// Reads the last `MAX_ENTRIES` valid entries, oldest first.
pub fn load(data_dir: &Path) -> Vec<Entry> {
    let Ok(raw) = fs::read_to_string(path(data_dir)) else {
        return Vec::new();
    };
    let mut entries: Vec<Entry> = raw
        .lines()
        .filter(|line| !line.trim().is_empty())
        .filter_map(|line| serde_json::from_str::<Entry>(line).ok())
        .collect();
    let extra = entries.len().saturating_sub(MAX_ENTRIES);
    if extra > 0 {
        entries.drain(..extra);
    }
    entries
}

/// Writes the last `MAX_ENTRIES` entries with secrets removed.
pub fn save(data_dir: &Path, entries: &[Entry]) -> Result<()> {
    let start = entries.len().saturating_sub(MAX_ENTRIES);
    let mut out = String::new();
    for entry in &entries[start..] {
        let clean = Entry {
            text: redact::text(&entry.text),
            ..entry.clone()
        };
        out.push_str(&serde_json::to_string(&clean)?);
        out.push('\n');
    }
    fs::create_dir_all(data_dir)?;
    store::atomic(&path(data_dir), out.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_last_200_redacted_and_skips_malformed_lines() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(dir.path()).is_empty());

        let mut entries: Vec<Entry> = (0..210)
            .map(|i| Entry {
                at: 1000 + i,
                level: Level::Error,
                text: format!("err {i} Bearer top-secret-token-{i:04}"),
                count: 1,
            })
            .collect();
        entries.last_mut().unwrap().count = 3;
        save(dir.path(), &entries).unwrap();

        let disk = fs::read_to_string(path(dir.path())).unwrap();
        assert!(!disk.contains("top-secret-token"), "{disk}");
        assert!(disk.contains("Bearer [redacted]"), "{disk}");

        let mut with_bad = disk;
        with_bad.push_str("not valid json\n{}\n");
        fs::write(path(dir.path()), with_bad).unwrap();

        let loaded = load(dir.path());
        assert_eq!(loaded.len(), MAX_ENTRIES);
        assert_eq!(loaded[0].text, "err 11 Bearer [redacted]");
        assert_eq!(loaded[MAX_ENTRIES - 2].count, 3);
        assert_eq!(loaded[MAX_ENTRIES - 1].count, 1);
    }
}
